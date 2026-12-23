// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{self as ast, AttrKind, Attribute};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;

use crate::Ctx;


/// The pipeline attributes of shader entry points and of the fields of the structs they pass:
/// `![loc = N]`, `![builtin: name]`, `![push_constant]`, `![group = G, binding = B]`, `![flat]`,
/// `![no_perspective]`, `![invariant]`, and the workgroup size `![compute(x, y, z)]`.
pub struct ShaderIo;

impl ShaderIo {
	/// Records the pipeline attributes of the function `item`; only a shader entry point takes
	/// them, and each of its parameters needs one.
	pub fn entry(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		kind: ast::TypeId,
		item: hir::ItemId,
	) -> Status<()> {
		let ast::TypeKind::Fun { args, ret, .. } = ctx.src.get(kind).kind else {
			return Success(());
		};
		let attr = ctx.get(item).attr;
		let is_shader = attr.is_shader();

		for (idx, thing) in ctx.src.extra_get(args).enumerate() {
			let pos = ctx.src.get(thing).pos;
			let io = Self::read(ctx, sum, ctx.src.get_attached(thing), pos)?;
			match (io, is_shader) {
				(Some(io), true) => ctx.cre.push_shader_meta(hir::ShaderMeta::Io {
					owner: hir::IoOwner::Param(item, idx as u32),
					attr: io,
				}),
				(Some(_), false) => ret_err!(
					sum,
					Message::error(
						PIPELINE_ATTRIBUTES_ONLY_ON_SHADER_ENTRY_POINTS,
						Label::new_pos(pos)
					)
				),
				(None, true) => {
					let (ast::ThingKind::NamedType(name, ..) | ast::ThingKind::NamedTypeVis(name, ..)) =
						ctx.src.get(thing).kind
					else {
						unreachable!()
					};
					ret_err!(
						sum,
						Message::error(
							SHADER_PARAMETER_X_NEEDS_A_PIPELINE_ATTRIBUTE.args(&[name.str(ctx.far)]),
							Label::new_pos(pos)
						)
					)
				}
				(None, false) => {}
			}
		}

		if let Some(ret) = ret {
			let pos = ctx.src.get(ret).pos;
			let io = Self::read(ctx, sum, ctx.src.get_attached(ret), pos)?;
			if io.is_none() && is_shader && !Self::fields_have_io(ctx, item) {
				ret_err!(
					sum,
					Message::error(
						SHADER_RESULT_NEEDS_A_PIPELINE_ATTRIBUTE,
						Label::new_pos(pos)
					)
				);
			}
			if let Some(io) = io {
				if !is_shader {
					ret_err!(
						sum,
						Message::error(
							PIPELINE_ATTRIBUTES_ONLY_ON_SHADER_ENTRY_POINTS,
							Label::new_pos(pos)
						)
					);
				}
				ctx.cre.push_shader_meta(hir::ShaderMeta::Io {
					owner: hir::IoOwner::Ret(item),
					attr: io,
				});
			}
		}

		if let Some(stage) = hir::ShaderStage::of(attr) {
			let pos = ret.map_or(ctx.src.get(kind).pos, |ret| ctx.src.get(ret).pos);
			let params: Vec<Span> = ctx
				.src
				.extra_get(args)
				.map(|t| ctx.src.get(t).pos)
				.collect();
			Self::check(ctx, sum, item, stage, &params, pos)?;
		}

		if attr.contains(hir::ItemAttr::ShaderCompute) {
			let size = Self::workgroup(ctx, sum, ctx.src.get_attached(id))?;
			ctx.cre.push_shader_meta(hir::ShaderMeta::Workgroup {
				item,
				x: size[0],
				y: size[1],
				z: size[2],
			});
		}

		Success(())
	}

	/// Checks the pipeline values of the entry point `item` against its stage: their types, the
	/// built-ins the stage has, and that no location or built-in is used twice.
	fn check(
		ctx: &mut Ctx,
		sum: &mut Summary,
		item: hir::ItemId,
		stage: hir::ShaderStage,
		params: &[Span],
		ret_pos: Span,
	) -> Status<()> {
		let hir::ItemKind::Function { kind, .. } = ctx.get(item).kind else {
			return Success(());
		};
		let hir::TypeKind::Fun { args, ret, .. } = ctx.get(kind).kind else {
			return Success(());
		};
		let named = |ctx: &Ctx, t| match *ctx.get(t) {
			hir::Thing::NamedType(_, ty) => ty,
			_ => unreachable!(),
		};

		// (attribute, type, position, is an output)
		let mut values = vec![];
		let arg_tys: Vec<hir::TypeId> = ctx
			.get_krate(kind.cid())
			.extra_get(args)
			.map(|t| named(ctx, t))
			.collect();
		for (idx, ty) in arg_tys.into_iter().enumerate() {
			if let Some(attr) = ctx.cre.io_of(hir::IoOwner::Param(item, idx as u32)) {
				values.push((attr, ty, params[idx], false));
			}
		}
		if let Some(attr) = ctx.cre.io_of(hir::IoOwner::Ret(item)) {
			values.push((attr, ret, ret_pos, true));
		} else if let hir::TypeKind::ItemStruct { fields, .. } = ctx.get(ret).kind {
			let krate = ctx.get_krate(ret.cid());
			let fields: Vec<(u32, hir::TypeId)> = krate
				.extra_get(fields)
				.enumerate()
				.map(|(idx, t)| (idx as u32, named(ctx, t)))
				.collect();
			for (idx, ty) in fields {
				if let Some(attr) = ctx
					.get_krate(ret.cid())
					.io_of(hir::IoOwner::Field(ret, idx))
				{
					values.push((attr, ty, ret_pos, true));
				}
			}
		}

		let mut seen: Vec<(String, bool)> = vec![];
		for (attr, ty, pos, output) in values {
			let name = match attr.kind {
				hir::IoKind::Location(loc) => {
					let scalar = Self::scalar_of(ctx, ty);
					if !matches!(
						scalar,
						Some(hir::TypeKind::Int(..) | hir::TypeKind::Float(_))
					) {
						let ty = ctx.type_name(sum, ty);
						ret_err!(
							sum,
							Message::error(
								TYPE_X_CANNOT_BE_X.args(&[&ty, "a `loc` value"]),
								Label::new_pos(pos)
							)
						);
					}
					let int = matches!(scalar, Some(hir::TypeKind::Int(..)));
					if int
						&& stage == hir::ShaderStage::Fragment
						&& !output
						&& attr.interp != hir::Interpolation::Flat
					{
						let ty = ctx.type_name(sum, ty);
						ret_err!(
							sum,
							Message::error(
								TYPE_X_CANNOT_BE_X.args(&[&ty, "a fragment input without `flat`"]),
								Label::new_pos(pos)
							)
						);
					}
					format!("loc = {loc}")
				}
				hir::IoKind::Builtin(b) => {
					let at = if output {
						b.output_stage()
					} else {
						b.input_stage()
					};
					if at != Some(stage) {
						let dir = if output { "an output" } else { "an input" };
						ret_err!(
							sum,
							Message::error(
								BUILTIN_X_IS_NOT_X_OF_X_SHADERS.args(&[b.name(), dir, stage.name()]),
								Label::new_pos(pos)
							)
						);
					}
					if !Self::is_builtin_type(ctx, b, ty) {
						ret_err!(
							sum,
							Message::error(
								BUILTIN_X_HAS_TYPE_X.args(&[b.name(), b.type_name()]),
								Label::new_pos(pos)
							)
						);
					}
					format!("builtin: {}", b.name())
				}
				hir::IoKind::PushConstant => {
					if !matches!(ctx.get(ty).kind, hir::TypeKind::ItemStruct { .. }) {
						let ty = ctx.type_name(sum, ty);
						ret_err!(
							sum,
							Message::error(
								TYPE_X_CANNOT_BE_X.args(&[&ty, "a push constant: it must be a struct"]),
								Label::new_pos(pos)
							)
						);
					}
					"push_constant".to_string()
				}
				hir::IoKind::Resource { group, binding } => {
					let texture = ctx.lang_type_of(ty).is_some_and(|key| key.is_resource());
					if !texture && !matches!(ctx.get(ty).kind, hir::TypeKind::Ref { .. }) {
						let ty = ctx.type_name(sum, ty);
						ret_err!(
							sum,
							Message::error(
								TYPE_X_CANNOT_BE_X.args(&[
									&ty,
									"a resource: it must be a reference (`&T`, `&mut [T]`) or a texture"
								]),
								Label::new_pos(pos)
							)
						);
					}
					format!("group = {group}, binding = {binding}")
				}
			};
			if seen.contains(&(name.clone(), output)) {
				let dir = if output { "outputs" } else { "inputs" };
				ret_err!(
					sum,
					Message::error(
						PIPELINE_VALUE_X_IS_USED_TWICE.args(&[&name, dir]),
						Label::new_pos(pos)
					)
				);
			}
			seen.push((name, output));
		}
		Success(())
	}

	/// The scalar kind of `ty`, or of the components of the vector `ty`.
	fn scalar_of(ctx: &Ctx, ty: hir::TypeId) -> Option<hir::TypeKind> {
		if ctx
			.lang_type_of(ty)
			.is_some_and(|key| key.vec_len().is_some())
			&& let hir::TypeKind::ItemStruct { fields, .. } = ctx.get(ty).kind
			&& let Some(first) = ctx.get_krate(ty.cid()).extra_get(fields).next()
			&& let hir::Thing::NamedType(_, elem) = *ctx.get(first)
		{
			return Self::scalar_of(ctx, elem);
		}
		match ctx.get(ty).kind {
			kind @ (hir::TypeKind::Int(..) | hir::TypeKind::Float(_) | hir::TypeKind::Bool) => Some(kind),
			_ => None,
		}
	}

	fn is_builtin_type(ctx: &Ctx, b: hir::Builtin, ty: hir::TypeId) -> bool {
		let len = ctx
			.lang_type_of(ty)
			.and_then(|key| key.vec_len())
			.unwrap_or(1);
		let want = match b.type_name() {
			"u32" => (1, hir::TypeKind::Int(32, false)),
			"f32" => (1, hir::TypeKind::Float(32)),
			"bool" => (1, hir::TypeKind::Bool),
			"vec4" => (4, hir::TypeKind::Float(32)),
			"uvec3" => (3, hir::TypeKind::Int(32, false)),
			_ => unreachable!(),
		};
		(len, Self::scalar_of(ctx, ty)) == (want.0, Some(want.1))
	}

	/// Whether the entry point `item` returns `()` or a struct each of whose fields is a pipeline
	/// value.
	fn fields_have_io(ctx: &Ctx, item: hir::ItemId) -> bool {
		let hir::ItemKind::Function { kind, .. } = ctx.get(item).kind else {
			return false;
		};
		let hir::TypeKind::Fun { ret, .. } = ctx.get(kind).kind else {
			return false;
		};
		match ctx.get(ret).kind {
			hir::TypeKind::Unit => true,
			hir::TypeKind::ItemStruct { fields, .. } => {
				let krate = ctx.get_krate(ret.cid());
				(0..fields.count()).all(|idx| krate.io_of(hir::IoOwner::Field(ret, idx)).is_some())
			}
			_ => false,
		}
	}

	/// Records the pipeline attributes of the fields of the struct `ty`.
	pub fn fields(
		ctx: &mut Ctx,
		sum: &mut Summary,
		fields: ast::ThingRng,
		ty: hir::TypeId,
	) -> Status<()> {
		for (idx, thing) in ctx.src.extra_get(fields).enumerate() {
			let pos = ctx.src.get(thing).pos;
			if let Some(io) = Self::read(ctx, sum, ctx.src.get_attached(thing), pos)? {
				ctx.cre.push_shader_meta(hir::ShaderMeta::Io {
					owner: hir::IoOwner::Field(ty, idx as u32),
					attr: io,
				});
			}
		}
		Success(())
	}

	/// The pipeline attributes in `attrs`, if any.
	fn read(
		ctx: &Ctx,
		sum: &mut Summary,
		attrs: Option<&Vec<Attribute>>,
		pos: Span,
	) -> Status<Option<hir::IoAttr>> {
		let Some(attrs) = attrs else {
			return Success(None);
		};

		let mut kinds = vec![];
		let mut group = None;
		let mut binding = None;
		let mut interp = hir::Interpolation::Smooth;
		let mut invariant = false;

		for a in attrs {
			let key = a.ident;
			match (ctx.sin.str(key.sid()), &a.kind) {
				("loc", _) => kinds.push(hir::IoKind::Location(Self::number(ctx, sum, a)?)),
				("builtin", AttrKind::Bin(val)) => {
					let Some(b) = hir::Builtin::parse(val.str(ctx.far)) else {
						ret_err!(
							sum,
							Message::error(
								UNKNOWN_BUILTIN_X.args(&[val.str(ctx.far)]),
								Label::new_pos(*val)
							)
						);
					};
					kinds.push(hir::IoKind::Builtin(b));
				}
				("builtin", _) => ret_err!(
					sum,
					Message::error(
						ATTRIBUTE_X_EXPECTS_X.args(&["builtin", "a name: `![builtin: position]`"]),
						Label::new_pos(key)
					)
				),
				("push_constant", AttrKind::One()) => kinds.push(hir::IoKind::PushConstant),
				("group", _) => group = Some(Self::number(ctx, sum, a)?),
				("binding", _) => binding = Some(Self::number(ctx, sum, a)?),
				("flat", AttrKind::One()) => interp = hir::Interpolation::Flat,
				("no_perspective", AttrKind::One()) => interp = hir::Interpolation::NoPerspective,
				("invariant", AttrKind::One()) => invariant = true,
				_ => ret_err!(
					sum,
					Message::error(
						UNKNOWN_ATTRIBUTE.args(&[key.str(ctx.far)]),
						Label::new_pos(key)
					)
				),
			}
		}

		match (group, binding) {
			(Some(group), Some(binding)) => kinds.push(hir::IoKind::Resource { group, binding }),
			(None, None) => {}
			_ => ret_err!(
				sum,
				Message::error(PIPELINE_VALUE_NEEDS_ONE_KIND, Label::new_pos(pos))
			),
		}

		match kinds[..] {
			[kind] => Success(Some(hir::IoAttr {
				kind,
				interp,
				invariant,
			})),
			_ => ret_err!(
				sum,
				Message::error(PIPELINE_VALUE_NEEDS_ONE_KIND, Label::new_pos(pos))
			),
		}
	}

	/// `![compute(x, y, z)]`; the sizes left out are 1.
	fn workgroup(ctx: &Ctx, sum: &mut Summary, attrs: Option<&Vec<Attribute>>) -> Status<[u32; 3]> {
		let mut size = [1; 3];
		let Some(attr) = attrs
			.into_iter()
			.flatten()
			.find(|a| a.ident.sid() == ctx.sin.sid_compute())
		else {
			return Success(size);
		};
		match &attr.kind {
			AttrKind::One() => {}
			AttrKind::Args(args) if args.len() <= 3 => {
				for (slot, &expr) in size.iter_mut().zip(args.iter()) {
					*slot = Self::literal(ctx, sum, attr, expr)?;
				}
			}
			_ => ret_err!(
				sum,
				Message::error(
					ATTRIBUTE_X_EXPECTS_X.args(&["compute", "up to three sizes: `![compute(64, 1, 1)]`"]),
					Label::new_pos(attr.ident)
				)
			),
		}
		Success(size)
	}

	fn number(ctx: &Ctx, sum: &mut Summary, a: &Attribute) -> Status<u32> {
		match a.kind {
			AttrKind::Set(expr) => Self::literal(ctx, sum, a, expr),
			_ => ret_err!(
				sum,
				Message::error(
					ATTRIBUTE_X_EXPECTS_X.args(&[a.ident.str(ctx.far), "an integer: `= 0`"]),
					Label::new_pos(a.ident)
				)
			),
		}
	}

	fn literal(ctx: &Ctx, sum: &mut Summary, a: &Attribute, expr: ast::ExprId) -> Status<u32> {
		let it = ctx.src.get(expr);
		if let ast::ExprKind::Number(span) = it.kind {
			let text: String = span.str(ctx.far).chars().filter(|&c| c != '_').collect();
			if let Ok(v) = text.parse::<u32>() {
				return Success(v);
			}
		}
		ret_err!(
			sum,
			Message::error(
				ATTRIBUTE_X_EXPECTS_X.args(&[a.ident.str(ctx.far), "an integer literal"]),
				Label::new_pos(it.pos)
			)
		)
	}
}
