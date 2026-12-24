// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::cell::RefCell;

use qwc_arena::Files;
use qwc_ast::self as ast;
use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Fail, Success},
	StatusApi, Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, CID, Deps, HPoit, PathApi, PrimTypes};
use qwc_resolve::{self as resolve, ImplFor, LocalScopeManager, Scope, ScopeMap};
use qwc_string_interner::{Sid, StrInterner};
use qwc_target::DialectOption;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{ItemLow, ty_interner::TypeInterner, type_p::TypeLow};


pub struct Ctx<'ast, 'hir, 'loc, 'imod> {
	pub src: &'ast ast::Krate,
	pub sin: &'ast StrInterner,
	pub far: &'ast Files,
	pub scp: &'ast ScopeMap,
	pub lscp: &'ast Scope,
	pub cre: &'hir mut hir::Krate,
	pub tin: &'hir mut TypeInterner,
	pub cmap: &'hir mut CacheMap,
	pub loc: &'loc mut LocalScopeManager,
	pub imods: &'imod [CID],
	pub ideps: &'imod mut Deps,
	pub prims: &'imod PrimTypes,
	pub type_impls: &'loc FxHashMap<hir::TypeId, TypeMethods>,
	pub path: hir::DefPathId,
	pub dialect: DialectOption,
}


pub struct TypeMethods {
	pub traits: FxHashMap<hir::TypeId, ast::ItemId>,
	pub inherent_methods: FxHashSet<Sid>,
	pub methods: FxHashMap<Sid, Vec<ast::ItemId>>,
}


pub struct LoopCtx {
	pub id: hir::LoopId,
	pub label: Option<Span>,
	pub ret_ty: Option<hir::TypeId>,
	pub opt_ty: bool,
	/// The `break`s with this target, fitted to the loop's type once it is known.
	pub breaks: Vec<hir::ExprId>,
}


pub struct FunCtx {
	pub ret_ty: Option<hir::TypeId>,
	#[allow(unused)]
	pub sign_pos: Span,
	pub loops: RefCell<Vec<LoopCtx>>,
	/// The generic block the function is written in.
	pub generic: Option<hir::ItemId>,
	pub is_closure: bool,
}

impl FunCtx {
	pub fn new_fun(ret_ty: hir::TypeId, sign_pos: Span) -> Self {
		Self {
			ret_ty: Some(ret_ty),
			sign_pos,
			loops: RefCell::new(vec![]),
			generic: None,
			is_closure: false,
		}
	}

	pub fn new_const(pos: Span) -> Self {
		Self {
			ret_ty: None,
			sign_pos: pos,
			loops: RefCell::new(vec![]),
			generic: None,
			is_closure: false,
		}
	}
}


#[derive(Clone)]
pub struct SpecInfo {
	pub generic: hir::ItemId,
	pub origin: hir::SpecOrigin,
	pub args: Vec<hir::AnyId>,
}

pub struct CacheMap {
	pub(crate) cache_type: FxHashMap<ast::TypeId, hir::TypeId>,
	pub(crate) cache_item: FxHashMap<ast::ItemId, Option<hir::ItemId>>,
	pub(crate) cache_expr: FxHashMap<ast::ExprId, hir::ExprId>,

	pub(crate) cache_generic_type: FxHashMap<(hir::TypeId, Vec<hir::AnyId>), hir::TypeId>,
	/// Instances by generic, template and arguments.
	pub(crate) cache_generic_item:
		FxHashMap<(hir::ItemId, hir::ItemId, Vec<hir::AnyId>), hir::ItemId>,
	pub(crate) cache_generic_expr: FxHashMap<(hir::ExprId, Vec<hir::AnyId>), hir::ExprId>,

	pub(crate) self_ty: Vec<hir::TypeId>,
	pub(crate) current_trait: Vec<hir::TypeId>,
	/// What each trait in `current_trait` requires.
	pub(crate) trait_reqs: Vec<hir::TypeRng>,
	/// The `self` parameter of the block of each trait in `current_trait`.
	pub(crate) receivers: Vec<Option<hir::TypeId>>,
	/// Stack of `(param_name, param_ty, place)` (including `"self"` at index 0 for methods) while lowering
	/// a function return type, used to resolve and validate `@param` / `@(a, b)` lifetimes.
	pub(crate) fn_ret_params: Vec<Vec<(Sid, hir::TypeId, Option<Span>)>>,
	pub(crate) lowering_types: FxHashSet<ast::TypeId>,
	/// The module outside of which a field or method cannot be used.
	pub(crate) seen_in: FxHashMap<hir::AnyId, ast::AnyId>,
	/// The structs, tuples and variants whose parts are being lowered.
	pub(crate) open_types: FxHashMap<ast::TypeId, hir::TypeId>,
	/// The instances of a template that was open when they were made; they get their parts once it
	/// has its own.
	pub(crate) open_insts: Vec<crate::OpenInst>,
	/// The functions whose body is being lowered or not lowered yet, and their instances.
	pub(crate) open_fns: FxHashSet<hir::ItemId>,
	/// The names of members whose declaration has an error: that they are missing is no second one.
	pub(crate) broken_members: FxHashSet<Sid>,
	pub(crate) open_fn_insts: Vec<crate::OpenFn>,
	/// The default methods of the traits whose body is not lowered yet.
	pub(crate) default_bodies: Vec<crate::DefaultBody>,
	/// How many instances are being made inside each other.
	pub(crate) spec_depth: u32,
	pub(crate) fn_depth: u32,

	pub(crate) unsafe_level: usize,
	pub(crate) relaxed_level: usize,
	pub(crate) volatile_level: usize,
	pub(crate) lit_infer: RefCell<crate::infer_lit::LitInferTable>,

	/// Next free `hir::LoopId` in this crate
	pub(crate) next_loop_id: u32,
	pub(crate) default_param_limit: Option<(hir::ItemId, u32)>,

	pub(crate) hidden_space: Option<crate::hidden_space::HiddenSig>,
	pub(crate) space_exprs: FxHashMap<crate::hidden_space::SpaceKey, hir::ExprId>,
	/// Lowering the type of a parameter bound to a resource (`![group = G, binding = B]`): a
	/// reference in it without a space takes the resource's.
	pub(crate) resource_param: bool,
	pub(crate) op_checks: Vec<crate::lang_op::OpCheck>,
	/// Written type arguments, checked against the requirements once every impl is known.
	pub(crate) req_checks: Vec<crate::ReqCheck>,
	/// The globals whose value is being lowered.
	pub(crate) open_lets: Vec<ast::ItemId>,
	/// The types, traits and places of the trait impls written in this crate.
	pub(crate) written_impls: Vec<(hir::TypeId, hir::TypeId, Span)>,
	/// The structs with a derived trait of methods, the trait, and where it is written.
	pub(crate) derived_parts: Vec<(hir::TypeId, hir::TypeId, Span)>,
	/// The structs whose comparison is being written out.
	pub(crate) open_structs: Vec<hir::TypeId>,
	/// Trait methods an instance needs and no impl gives.
	pub(crate) missing_methods: Vec<(hir::TypeId, hir::TypeId, Span)>,
	/// The impls of each trait, by its path without arguments.
	pub(crate) trait_impls:
		FxHashMap<Option<hir::DefPathId>, Vec<(hir::TypeId, hir::TypeId, crate::bounds::ImplRef)>>,
	pub(crate) materialized: FxHashSet<(hir::TypeId, hir::TypeId)>,
	/// Requirements being proved, against one that depends on itself.
	pub(crate) proving: Vec<(hir::TypeId, hir::TypeId)>,
	/// The parameters of a generic of this crate, as the arguments of its own block.
	pub(crate) own_args: FxHashMap<hir::ItemId, Vec<hir::AnyId>>,
	/// Impls built by `![derive]`; they have no source, so `type_impls` does not list them.
	pub(crate) derived_impls: Vec<hir::ItemId>,
	/// The impls of the closures among them.
	pub(crate) closures: FxHashSet<hir::ItemId>,
	/// The items of the closures written in each generic block and outside of one.
	pub(crate) closure_items: FxHashMap<Option<hir::ItemId>, Vec<hir::ItemId>>,
	/// The generic and the template of the generic types bound to `type::` keys.
	pub(crate) lang_generic: FxHashMap<hir::LangKey, (hir::ItemId, hir::TypeId)>,
	/// Places read through `Index` or `Deref`, to build again through `IndexMut` or `DerefMut`
	/// when a method takes them by `&mut self`.
	pub(crate) imm_places: FxHashMap<hir::ExprId, crate::expr_p::ImmPlace>,
	pub(crate) generic_headers: FxHashMap<ast::ItemId, hir::ItemId>,
	/// The generic block of an item or type written in one; the block's own list is filled only
	/// once all its items are lowered.
	pub(crate) generic_items: FxHashMap<hir::ItemId, hir::ItemId>,
	pub(crate) generic_types: FxHashMap<hir::TypeId, hir::ItemId>,
	/// The crate, module or generic block each item is written in.
	pub(crate) item_scopes: FxHashMap<ast::ItemId, ast::AnyId>,
	/// The generic block each item written in one belongs to.
	pub(crate) generic_blocks: FxHashMap<ast::ItemId, ast::ItemId>,
	/// The scope each impl is declared in; an impl lowered from a lookup elsewhere takes it.
	pub(crate) impl_containers: FxHashMap<ast::ItemId, ast::AnyId>,
	pub(crate) scope_paths: FxHashMap<ast::AnyId, hir::DefPathId>,
}

impl<'ast, 'hir, 'loc, 'imod> Ctx<'ast, 'hir, 'loc, 'imod> {
	/// The path of the items declared in `scope`: a module adds its name, other scopes add nothing.
	pub fn scope_path(&mut self, scope: ast::AnyId) -> Option<hir::DefPathId> {
		if let Some(&path) = self.cmap.scope_paths.get(&scope) {
			return Some(path);
		}
		let parent = self.scp.get(&scope)?.parent?;
		let base = self.scope_path(parent)?;
		let path = match scope.kind() {
			ast::id::NodeKind::Item => {
				let it = self.src.get(ast::ItemId::from_any(scope));
				match it.kind {
					ast::ItemKind::Module(..) | ast::ItemKind::ModuleFile(..) => {
						self.cre.push(hir::DefPath::Path {
							base,
							name: it.name?.sid(),
						})
					}
					ast::ItemKind::Generic { .. } => base,
					_ => return None,
				}
			}
			_ => return None,
		};
		self.cmap.scope_paths.insert(scope, path);
		Some(path)
	}

	/// The trait bound to `key`; operators and conversions find their trait only this way.
	pub fn lang_trait(&self, sum: &mut Summary, key: hir::LangKey, pos: Span) -> Status<hir::TypeId> {
		let Some(item) = self
			.cre
			.lang_item(key)
			.or_else(|| self.ideps.lang_item(key))
		else {
			ret_err!(
				sum,
				Message::error(
					LANG_ITEM_X_IS_NOT_BOUND.args(&[key.name()]),
					Label::new_pos(pos)
				)
			);
		};
		let hir::ItemKind::Using { kind } = self.get(item).kind else {
			unreachable!()
		};

		Success(match self.get(kind).kind {
			hir::TypeKind::GenericRaw { kind, .. } => kind,
			_ => kind,
		})
	}

	/// `?T` and `<T ! E>` for the instances of the types bound to `type::Option` and `type::Result`.
	fn lang_type_name(&self, sum: &mut Summary, id: hir::TypeId) -> Option<String> {
		let spec = self.spec_of_type(id)?;
		let mut arg = |idx: usize| self.type_name(sum, hir::TypeId::from_any(spec.args[idx]));
		match self.lang_type_of(id)? {
			hir::LangKey::TypeOption => Some(format!("?{}", arg(0))),
			hir::LangKey::TypeResult => Some(format!("<{} ! {}>", arg(0), arg(1))),
			_ => None,
		}
	}

	/// The `type::` key bound to `ty`, or to the generic type `ty` is an instance of.
	pub fn lang_type_of(&self, ty: hir::TypeId) -> Option<hir::LangKey> {
		let template = match self.spec_of_type(ty) {
			Some(SpecInfo {
				origin: hir::SpecOrigin::Type(template),
				..
			}) => template,
			_ => ty,
		};
		hir::LangKey::ALL
			.iter()
			.copied()
			.filter(|key| key.ns() == hir::LangNs::Type)
			.find(|&key| {
				let item = self
					.cre
					.lang_item(key)
					.or_else(|| self.ideps.lang_item(key));
				item.is_some_and(
					|item| matches!(self.get(item).kind, hir::ItemKind::Using { kind } if kind == template),
				)
			})
	}

	pub fn spec_of_path(&self, path: hir::DefPathId) -> Option<SpecInfo> {
		let hir::DefPath::Spec {
			generic,
			origin,
			args,
			..
		} = *self.get(path)
		else {
			return None;
		};

		let args = self.get_krate(args.cid()).extra_any_get(args).collect();
		Some(SpecInfo {
			generic,
			origin,
			args,
		})
	}

	pub fn spec_of_type(&self, ty: hir::TypeId) -> Option<SpecInfo> {
		self
			.get(ty)
			.kind
			.path()
			.and_then(|path| self.spec_of_path(path))
	}

	pub fn base_path(&self, mut path: hir::DefPathId) -> hir::DefPathId {
		while let hir::DefPath::Spec { base, .. } = *self.get(path) {
			path = base;
		}
		path
	}

	pub fn get_krate(&self, cid: CID) -> &hir::Krate {
		if cid == self.cre.cid() {
			self.cre
		} else {
			self.ideps.get(cid)
		}
	}

	pub fn resolve_infer(&self, ty: hir::TypeId) -> hir::TypeId {
		match self.get(ty).kind {
			hir::TypeKind::InferInt(v) | hir::TypeKind::InferFloat(v) => {
				self.cmap.lit_infer.borrow_mut().resolve(v).unwrap_or(ty)
			}
			hir::TypeKind::Array(..) => self.cmap.lit_infer.borrow().resolve_seq(ty),
			_ => ty,
		}
	}


	fn len_name(&self, len: hir::ExprId) -> String {
		crate::specialize::const_count(self, len).map_or_else(|| "_".to_string(), |n| n.to_string())
	}

	pub fn poit<T: hir::HirKind + hir::GetApi<T> + PathApi>(&self, id: hir::HirId<T>) -> HPoit {
		HPoit::new(self.cre, self.ideps, self.sin, self.get(id).path())
	}

	pub fn poit_path(&self, path: hir::DefPathId) -> HPoit {
		HPoit::new(self.cre, self.ideps, self.sin, path)
	}

	pub fn type_path(&self, id: hir::TypeId) -> Option<hir::DefPathId> {
		let ty = self.get(id);
		match ty.kind {
			hir::TypeKind::ItemStruct { path, .. }
			| hir::TypeKind::ItemTuple { path, .. }
			| hir::TypeKind::ItemTrait { path, .. }
			| hir::TypeKind::ItemEnum { path, .. }
			| hir::TypeKind::ItemFlag { path, .. }
			| hir::TypeKind::ItemVariant { path, .. } => Some(path),
			hir::TypeKind::GenericRaw { kind, .. } => self.type_path(kind),
			hir::TypeKind::TraitFrom { trait_ty, .. } => self.type_path(trait_ty),
			hir::TypeKind::Ref { kind, .. } | hir::TypeKind::Ptr { kind, .. } => self.type_path(kind),
			_ => None,
		}
	}


	pub fn get<T: hir::HirKind + hir::GetApi<T>>(&self, id: hir::HirId<T>) -> &T {
		self.get_krate(id.cid()).get(id)
	}

	pub fn extra_get<T: hir::HirKind>(
		&self,
		rng: hir::Rng<T>,
	) -> impl Iterator<Item = hir::HirId<T>> {
		self.get_krate(rng.cid()).extra_get(rng)
	}


	/// What a function of the type `ty` takes, `self` first, and what it returns.
	pub fn sign_of(&self, ty: hir::TypeId) -> Option<(Vec<hir::TypeId>, hir::TypeId)> {
		let hir::TypeKind::Fun {
			self_kind,
			args,
			ret,
			..
		} = self.get(ty).kind
		else {
			return None;
		};
		let args = self.extra_get(args).filter_map(|id| match *self.get(id) {
			hir::Thing::NamedType(_, ty) => Some(ty),
			_ => None,
		});
		Some((self_kind.into_iter().chain(args).collect(), ret))
	}


	fn nominal_name(&self, sum: &mut Summary, path: hir::DefPathId) -> String {
		let base = self.poit_path(self.base_path(path)).to_string();

		let Some(spec) = self.spec_of_path(path) else {
			return base;
		};

		let args = spec
			.args
			.iter()
			.map(|&arg| match arg.kind() {
				hir::id::NodeKind::Type => self.type_name(sum, hir::TypeId::from_any(arg)),
				hir::id::NodeKind::Expr => {
					match crate::specialize::const_arg(self, hir::ExprId::from_any(arg)) {
						Some(c) => format!("{c:?}"),
						None => "_".to_string(),
					}
				}
				_ => unreachable!(),
			})
			.collect::<Vec<_>>();

		if crate::Specialization::has_receiver(self, spec.generic) {
			let recv = match self.get(hir::TypeId::from_any(spec.args[0])).kind {
				hir::TypeKind::Ref { ism: false, .. } => "&self",
				hir::TypeKind::Ref { ism: true, .. } => "&uniq self",
				_ if args.len() == 1 => return base,
				_ => return format!("{base}<{}>", args[1..].join(", ")),
			};
			return format!(
				"{base}({})",
				[&[recv.to_string()], &args[1..]].concat().join(", ")
			);
		}
		format!("{base}<{}>", args.join(", "))
	}

	/// A hidden address space prints as if it were not written.
	fn space_name(&self, sum: &mut Summary, addrspace: Option<hir::ExprId>) -> String {
		let Some(addr) = addrspace else {
			return String::new();
		};
		if let hir::ExprKind::GenericExpr { .. } = self.get(addr).kind {
			return String::new();
		}
		let eval = Evaluator::new(self.cre, self.ideps);
		format!(":{} ", eval.eval(sum, addr).unwrap().get_u64(sum).unwrap())
	}

	pub fn type_name(&self, sum: &mut Summary, id: hir::TypeId) -> String {
		if let Some(name) = self.lang_type_name(sum, id) {
			return name;
		}

		let it = self.get(id);

		match it.kind {
			// Generic
			hir::TypeKind::GenericType { generic, idx } => {
				let hir::ItemKind::GenericNS { args, .. } = self.get(generic).kind else {
					unreachable!()
				};
				let Some(thing) = self.extra_get(args).nth(idx as usize) else {
					unreachable!()
				};

				let (hir::Thing::Name(name)
				| hir::Thing::NamedType(name, _)
				| hir::Thing::DefaultType(name, _)) = *self.get(thing)
				else {
					unreachable!()
				};
				self.sin.str(name).to_string()
			}
			hir::TypeKind::GenericRaw { kind, .. } => self.type_name(sum, kind),
			hir::TypeKind::GenericSelfType => "Self".to_string(),
			hir::TypeKind::AssociatedType { trait_ty, idx } => {
				let (owner, of) = match self.get(trait_ty).kind {
					hir::TypeKind::TraitFrom { hidden, trait_ty } => (hidden, trait_ty),
					_ => (trait_ty, trait_ty),
				};
				// The trait has no names yet while its own methods are lowered.
				let name = crate::Bounds::assoc_names(self, of)
					.get(idx as usize)
					.map_or(idx.to_string(), |&name| self.sin.str(name).to_string());
				format!("{}::{}", self.type_name(sum, owner), name)
			}
			hir::TypeKind::Error => "{error}".to_string(),

			// Primitive
			hir::TypeKind::Unit => "()".to_string(),
			hir::TypeKind::Never => "!".to_string(),
			hir::TypeKind::Bool => "bool".to_string(),
			hir::TypeKind::Char => "char".to_string(),
			hir::TypeKind::Str => "str".to_string(),

			hir::TypeKind::Int(bits, true) => format!("i{}", bits),
			hir::TypeKind::Int(bits, false) => format!("u{}", bits),

			hir::TypeKind::Float(bits) => format!("f{}", bits),
			hir::TypeKind::InferInt(v) => {
				if let Some(t) = self.cmap.lit_infer.borrow_mut().resolve(v) {
					self.type_name(sum, t)
				} else {
					"{integer}".to_string()
				}
			}
			hir::TypeKind::InferFloat(v) => {
				if let Some(t) = self.cmap.lit_infer.borrow_mut().resolve(v) {
					self.type_name(sum, t)
				} else {
					"{float}".to_string()
				}
			}

			hir::TypeKind::Meta(kind) => format!("#{}", self.type_name(sum, kind)),

			hir::TypeKind::ArchInt(true) => "isize".to_string(),
			hir::TypeKind::ArchInt(false) => "usize".to_string(),

			// Reference
			hir::TypeKind::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				view,
				..
			} => format!(
				"&{}{}{}{}",
				self.space_name(sum, addrspace),
				if view.is_partial() {
					"{...} "
				} else if poly_mut {
					"?uniq "
				} else if ism {
					"uniq "
				} else {
					""
				},
				"",
				self.type_name(sum, kind)
			),

			hir::TypeKind::Ptr {
				kind,
				ism,
				addrspace,
			} => format!(
				"^{}{}{}",
				self.space_name(sum, addrspace),
				if ism { "mut " } else { "" },
				self.type_name(sum, kind)
			),

			// Vector
			hir::TypeKind::VScale(sub) => format!("[{} *]", self.type_name(sum, sub)),
			hir::TypeKind::Vector(sub, len) => {
				let n = self.len_name(len);
				format!("[{} * {n}]", self.type_name(sum, sub))
			}

			// Array
			hir::TypeKind::Slice(sub) => format!("[{}]", self.type_name(sum, sub)),
			hir::TypeKind::Array(sub, len) => {
				let n = self.len_name(len);
				format!("[{}; {n}]", self.type_name(sum, sub))
			}

			// Combinated
			hir::TypeKind::ItemStruct { path, .. } | hir::TypeKind::ItemTuple { path, .. } => {
				self.nominal_name(sum, path)
			}

			hir::TypeKind::Struct(fields) => {
				let krate = self.get_krate(id.cid());
				let mut fields_str = vec![];
				for fid in krate.extra_get(fields) {
					let hir::Thing::NamedType(name, kind) = *krate.get(fid) else {
						unreachable!()
					};
					fields_str.push(format!(
						"{}: {}",
						self.sin.str(name),
						self.type_name(sum, kind)
					));
				}
				format!("{{{}}}", fields_str.join(", "))
			}

			hir::TypeKind::Tuple(fields) => {
				let krate = self.get_krate(id.cid());
				let fields_str: Vec<_> = krate
					.extra_get(fields)
					.map(|fid| self.type_name(sum, fid))
					.collect();
				format!("({})", fields_str.join(", "))
			}

			hir::TypeKind::Range(sub) => format!("..{}", self.type_name(sum, sub)),

			// Trait
			hir::TypeKind::ItemTrait { path, .. } => self.nominal_name(sum, path),
			hir::TypeKind::DynTrait(inner, types) => {
				let types = self
					.extra_get(types)
					.filter_map(|id| match *self.get(id) {
						hir::Thing::NamedType(name, ty) => Some(format!(
							" ({} = {})",
							self.sin.str(name),
							self.type_name(sum, ty)
						)),
						_ => None,
					})
					.collect::<String>();
				format!("dyn {}{types}", self.type_name(sum, inner))
			}

			hir::TypeKind::TraitFrom { trait_ty, hidden } => format!(
				"{} $({})",
				self.type_name(sum, trait_ty),
				self.type_name(sum, hidden)
			),

			// Enum
			hir::TypeKind::ItemEnum { path, .. }
			| hir::TypeKind::ItemFlag { path, .. }
			| hir::TypeKind::ItemVariant { path, .. } => self.nominal_name(sum, path),

			// Function
			hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
				named,
			} => {
				let krate = self.get_krate(id.cid());
				let mut args_str = vec![];
				let count = args.count() as usize + self_kind.is_some() as usize;
				let first_named = count - named as usize;

				if let Some(id) = self_kind {
					args_str.push(self.type_name(sum, id));
				}

				for id in krate.extra_get(args) {
					let hir::Thing::NamedType(name, kind) = *krate.get(id) else {
						unreachable!()
					};

					let kind = self.type_name(sum, kind);
					if args_str.len() >= first_named {
						args_str.push(format!("?{}: {kind}", self.sin.str(name)));
					} else {
						args_str.push(kind);
					}
				}

				let ret_name = self.type_name(sum, ret);
				format!("fun({}) -> {}", args_str.join(", "), ret_name)
			}
		}
	}
}


#[macro_export]
macro_rules! ctx {
	($lscp:ident -> $ctx:expr) => {
		&mut Ctx {
			cre: $ctx.cre,
			tin: $ctx.tin,
			cmap: $ctx.cmap,
			imods: $ctx.imods,
			ideps: $ctx.ideps,
			prims: $ctx.prims,
			src: $ctx.src,
			sin: $ctx.sin,
			far: $ctx.far,
			scp: $ctx.scp,
			type_impls: $ctx.type_impls,
			loc: &mut *$ctx.loc,
			path: $ctx.path,
			$lscp,
			dialect: $ctx.dialect,
		}
	};

	($lscp:ident, $path:ident -> $ctx:expr) => {
		&mut Ctx {
			cre: $ctx.cre,
			tin: $ctx.tin,
			cmap: $ctx.cmap,
			imods: $ctx.imods,
			ideps: $ctx.ideps,
			prims: $ctx.prims,
			src: $ctx.src,
			sin: $ctx.sin,
			far: $ctx.far,
			scp: $ctx.scp,
			type_impls: $ctx.type_impls,
			loc: &mut *$ctx.loc,
			$lscp,
			path: $path,
			dialect: $ctx.dialect,
		}
	};

	(path $path:ident -> $ctx:expr) => {
		&mut Ctx {
			cre: $ctx.cre,
			tin: $ctx.tin,
			cmap: $ctx.cmap,
			imods: $ctx.imods,
			ideps: $ctx.ideps,
			prims: $ctx.prims,
			src: $ctx.src,
			sin: $ctx.sin,
			far: $ctx.far,
			scp: $ctx.scp,
			type_impls: $ctx.type_impls,
			loc: &mut *$ctx.loc,
			lscp: $ctx.lscp,
			path: $path,
			dialect: $ctx.dialect,
		}
	};

	(loc $loc:ident -> $ctx:expr) => {
		&mut Ctx {
			cre: $ctx.cre,
			tin: $ctx.tin,
			cmap: $ctx.cmap,
			imods: $ctx.imods,
			ideps: $ctx.ideps,
			prims: $ctx.prims,
			src: $ctx.src,
			sin: $ctx.sin,
			far: $ctx.far,
			scp: $ctx.scp,
			type_impls: $ctx.type_impls,
			loc: &mut $loc,
			lscp: $ctx.lscp,
			path: $ctx.path,
			dialect: $ctx.dialect,
		}
	};
}


pub struct HGen;

impl<'ast, 'imod> HGen {
	#[allow(clippy::too_many_arguments)]
	pub fn low(
		src: &'ast ast::Krate,
		sin: &'ast StrInterner,
		far: &'ast Files,
		scp: &'ast ScopeMap,
		implst: Vec<ImplFor>,
		imods: &'imod [CID],
		ideps: &'imod mut Deps,
		dialect: DialectOption,
	) -> (Option<CID>, Summary) {
		let cid = ideps.get_next_id();
		let mut cre = hir::Krate::new(cid);

		let own_prims = ideps.prims().is_none();
		let prims = match ideps.prims() {
			Some(prims) => *prims,
			None => hir::PrimTypes::create(&mut cre),
		};
		let mut tin = TypeInterner::new();
		let mut sum = Summary::new();
		let mut cmap = CacheMap {
			cache_type: FxHashMap::default(),
			cache_item: FxHashMap::default(),
			cache_expr: FxHashMap::default(),
			cache_generic_type: FxHashMap::default(),
			cache_generic_item: FxHashMap::default(),
			cache_generic_expr: FxHashMap::default(),
			self_ty: vec![],
			current_trait: vec![],
			trait_reqs: vec![],
			receivers: vec![],
			fn_ret_params: vec![],
			lowering_types: FxHashSet::default(),
			seen_in: FxHashMap::default(),
			open_types: FxHashMap::default(),
			open_insts: vec![],
			open_fns: FxHashSet::default(),
			broken_members: FxHashSet::default(),
			open_fn_insts: vec![],
			default_bodies: vec![],
			fn_depth: 0,
			spec_depth: 0,
			unsafe_level: 0,
			relaxed_level: 0,
			volatile_level: 0,
			lit_infer: RefCell::new(crate::infer_lit::LitInferTable::default()),
			next_loop_id: 0,
			default_param_limit: None,
			hidden_space: None,
			space_exprs: FxHashMap::default(),
			resource_param: false,
			req_checks: vec![],
			open_lets: vec![],
			written_impls: vec![],
			derived_parts: vec![],
			open_structs: vec![],
			missing_methods: vec![],
			trait_impls: FxHashMap::default(),
			materialized: FxHashSet::default(),
			proving: vec![],
			own_args: FxHashMap::default(),
			op_checks: vec![],
			derived_impls: vec![],
			lang_generic: FxHashMap::default(),
			imm_places: FxHashMap::default(),
			generic_headers: FxHashMap::default(),
			closures: FxHashSet::default(),
			closure_items: FxHashMap::default(),
			generic_items: FxHashMap::default(),
			generic_types: FxHashMap::default(),
			item_scopes: FxHashMap::default(),
			generic_blocks: FxHashMap::default(),
			impl_containers: FxHashMap::default(),
			scope_paths: FxHashMap::default(),
		};
		let mut loc = LocalScopeManager::default();

		let root = src.root().unwrap();
		let root_it = src.get(root);
		let root_name = root_it
			.name
			.map(|n| n.sid())
			.or_else(|| match *src.get(root_it.path) {
				ast::DefPath::Root(sid) => Some(sid),
				_ => None,
			})
			.or_else(|| sin.get("main"))
			.unwrap_or_else(|| sin.sid_entry());
		let root_path = cre.push(hir::DefPath::Root(root_name));
		let lscp = scp.get(&root.to_any()).unwrap();
		cmap.scope_paths.insert(root.to_any(), root_path);

		// Pre 1
		let type_impls = match Self::pre1(
			&mut Ctx {
				cre: &mut cre,
				tin: &mut tin,
				cmap: &mut cmap,
				src,
				sin,
				far,
				scp,
				lscp,
				imods,
				ideps,
				prims: &prims,
				type_impls: &FxHashMap::default(),
				loc: &mut loc,
				path: root_path,
				dialect,
			},
			&mut sum,
			implst,
		) {
			Err(..) => return (None, sum),
			Ok(v) => v,
		};
		// What was looked up until now did not know the impls of this crate.
		cmap.trait_impls.clear();

		// Start
		{
			let ctx = &mut Ctx {
				cre: &mut cre,
				tin: &mut tin,
				cmap: &mut cmap,
				src,
				sin,
				far,
				scp,
				lscp,
				imods,
				ideps,
				prims: &prims,
				type_impls: &type_impls,
				loc: &mut loc,
				path: root_path,
				dialect,
			};
			crate::DefaultMethods::low_bodies(ctx, &mut sum);
			if let Success(Some(root)) = ItemLow::low(ctx, &mut sum, root) {
				ctx.cre.set_root(root);
				crate::DefaultMethods::low_bodies(ctx, &mut sum);
				crate::ClosureLow::attach(ctx, root);
			}
		}

		Self::reexports(&mut cre, &cmap, scp);
		cre.mark_reached();

		crate::infer_lit::zonk_krate(
			&mut cre,
			ideps,
			far,
			&prims,
			&mut cmap.lit_infer.borrow_mut(),
			&mut sum,
		);

		let ctx = &mut Ctx {
			cre: &mut cre,
			tin: &mut tin,
			cmap: &mut cmap,
			src,
			sin,
			far,
			scp,
			lscp,
			imods,
			ideps,
			prims: &prims,
			type_impls: &type_impls,
			loc: &mut loc,
			path: root_path,
			dialect,
		};
		if sum.sumerr() == 0 {
			crate::Bounds::materialize_marked(ctx, &mut sum);
			crate::infer_lit::zonk_krate(
				ctx.cre,
				ctx.ideps,
				far,
				&prims,
				&mut ctx.cmap.lit_infer.borrow_mut(),
				&mut sum,
			);
		}
		if sum.sumerr() == 0 {
			crate::GlobalValue::compute_all(ctx, &mut sum);
		}
		crate::LangOp::check_literals(ctx, &mut sum);
		crate::Bounds::check_reqs(ctx, &mut sum);
		crate::Bounds::check_overlaps(ctx, &mut sum);
		crate::Bounds::check_markers(ctx, &mut sum);
		crate::Derive::check_parts(ctx, &mut sum);

		crate::dialect_p::DialectCheck {
			cre: &cre,
			deps: ideps,
			src,
			sin,
			cmap: &cmap,
		}
		.run(dialect, &mut sum);

		if own_prims {
			ideps.set_prims(prims);
		}
		ideps.add(cre);

		(Some(cid), sum)
	}


	/// Records what each namespace exports through `pub use`.
	fn reexports(cre: &mut hir::Krate, cmap: &CacheMap, scp: &ScopeMap) {
		let namespaces = cmap
			.cache_item
			.iter()
			.filter_map(|(&ast_id, &id)| Some((ast_id, id?)))
			.filter(|&(_, id)| {
				matches!(
					cre.get(id).kind,
					hir::ItemKind::RootNS { .. } | hir::ItemKind::NameSpace { .. }
				)
			})
			.collect::<Vec<_>>();

		for (ast_id, ns) in namespaces {
			let Some(scope) = scp.get(&ast_id.to_any()) else {
				continue;
			};
			for import in scope
				.import
				.iter()
				.filter(|i| i.vis == ast::Visibility::Public)
			{
				for &name in &import.bound {
					let Some(&(kind, _)) = scope.get(&name) else {
						continue;
					};
					if let Some(kind) = Self::reexport_of(cre, cmap, kind) {
						cre.push_reexport(ns, name, kind);
					}
				}
			}
		}
	}

	fn reexport_of(
		cre: &hir::Krate,
		cmap: &CacheMap,
		kind: resolve::ScopeKind,
	) -> Option<hir::ReExport> {
		let item = |id: &ast::ItemId| cmap.cache_item.get(id).copied().flatten();
		let symbol = |id: hir::ItemId| cre.get(id).symbol_kind();

		Some(match kind {
			resolve::ScopeKind::Ast(kind) => match kind {
				resolve::ScopeKindAst::Type(id) => {
					let hir::ItemKind::Using { kind } = cre.get(item(&id)?).kind else {
						return None;
					};
					hir::ReExport::Type(kind)
				}
				resolve::ScopeKindAst::GenericType(generic, ty) => {
					hir::ReExport::GenericType(item(&generic)?, *cmap.cache_type.get(&ty)?)
				}
				resolve::ScopeKindAst::Expr(id) => {
					let id = item(&id)?;
					hir::ReExport::Expr(id, symbol(id)?)
				}
				resolve::ScopeKindAst::GenericExpr(generic, id) => {
					let id = item(&id)?;
					hir::ReExport::GenericExpr(item(&generic)?, id, symbol(id)?)
				}
				resolve::ScopeKindAst::Member(id, generic, name) => {
					let (of, ty) = match generic {
						Some(ty) => (Some(item(&id)?), *cmap.cache_type.get(&ty)?),
						None => {
							let hir::ItemKind::Using { kind } = cre.get(item(&id)?).kind else {
								return None;
							};
							(None, kind)
						}
					};
					let idx = cre.member_names(ty)?.iter().position(|&n| n == name)?;
					hir::ReExport::Member(of, ty, idx as u32)
				}
				resolve::ScopeKindAst::Module(id) => hir::ReExport::NameSpace(item(&id)?),
				_ => return None,
			},
			resolve::ScopeKind::Hir(kind) => match kind {
				resolve::ScopeKindHir::Type(ty) => hir::ReExport::Type(ty),
				resolve::ScopeKindHir::GenericType(generic, ty) => hir::ReExport::GenericType(generic, ty),
				resolve::ScopeKindHir::Expr(id, ty) => hir::ReExport::Expr(id, ty),
				resolve::ScopeKindHir::GenericExpr(generic, id, ty) => {
					hir::ReExport::GenericExpr(generic, id, ty)
				}
				resolve::ScopeKindHir::Member(of, ty, idx) => hir::ReExport::Member(of, ty, idx),
				resolve::ScopeKindHir::Module(id) => hir::ReExport::NameSpace(id),
			},
		})
	}


	fn pre1(
		ctx: &mut Ctx,
		sum: &mut Summary,
		implst: Vec<ImplFor>,
	) -> Result<FxHashMap<hir::TypeId, TypeMethods>, ()> {
		let mut type_impls: FxHashMap<hir::TypeId, TypeMethods> = FxHashMap::default();

		let root = ctx.src.root().unwrap();
		if let ast::ItemKind::Krate(rng) = ctx.src.get(root).kind {
			TypeLow::note_generic_blocks(ctx, rng, root.to_any(), None);
			ItemLow::traits_first(ctx, sum, rng);
		}

		for ImplFor { container, item } in implst {
			ctx.cmap.impl_containers.insert(item, container);
			let ast::ItemKind::Impl {
				type_ty,
				trait_ty,
				ctn: fields,
			} = ctx.src.get(item).kind
			else {
				unreachable!()
			};

			let lscp = ctx.scp.get(&container).unwrap();
			let ctx = ctx!(lscp -> ctx);

			if TypeLow::check_impl_header(ctx, sum, type_ty, trait_ty).is_fail() {
				continue;
			}
			let type_ty = match TypeLow::low(ctx, sum, type_ty) {
				Success(v) => v,
				Fail => continue,
			};
			if let hir::TypeKind::Ref { .. } = ctx.get(type_ty).kind {
				let it = ctx.src.get(item);
				let name = ctx.type_name(sum, type_ty);
				sum.add(Message::error(
					IMPL_FOR_A_REFERENCE_X.args(&[&name]),
					Label::new_pos(it.pos),
				));
				continue;
			}

			let trait_span = trait_ty.map(|id| ctx.src.get(id).pos);
			let trait_ty = match trait_ty.map(|id| TypeLow::low(ctx, sum, id)).transpose() {
				Success(v) => v,
				Fail => continue,
			};


			let defaults = trait_ty.map_or(vec![], |ty| crate::DefaultMethods::names(ctx, ty));

			// Reg
			let reg = |tyfuns: &mut TypeMethods| -> Result<(), Message> {
				if let Some(trait_ty) = trait_ty
					&& tyfuns.traits.insert(trait_ty, item).is_some()
				{
					let scratch = &mut Summary::new();
					let names = [
						&ctx.type_name(scratch, trait_ty)[..],
						&ctx.type_name(scratch, type_ty),
					];
					return Err(Message::error(
						TRAIT_X_HAS_ANOTHER_IMPL_FOR_X.args(&names),
						Label::new_pos(trait_span.unwrap()),
					));
				}

				for id in ctx.src.extra_get(fields) {
					if let ast::Field {
						kind: ast::FieldKind::Fun { .. },
						pos,
						name,
						..
					} = ctx.src.get(id)
					{
						let sid = name.unwrap().sid();

						if trait_ty.is_none() && !tyfuns.inherent_methods.insert(sid) {
							return Err(Message::error(DUPLICATE_IDENTIFIER, Label::new_pos(*pos)));
						}

						let list = tyfuns.methods.entry(sid).or_default();
						if !list.contains(&item) {
							list.push(item);
						}
					}
				}
				for &sid in &defaults {
					let list = tyfuns.methods.entry(sid).or_default();
					if !list.contains(&item) {
						list.push(item);
					}
				}

				Ok(())
			};


			// Entry Api
			use std::collections::hash_map::Entry::*;

			match type_impls.entry(type_ty) {
				Occupied(mut entry) => {
					if let Err(msg) = reg(entry.get_mut()) {
						sum.add(msg);
						continue;
					};
				}

				Vacant(entry) => {
					let tyfuns = TypeMethods {
						traits: FxHashMap::default(),
						methods: FxHashMap::default(),
						inherent_methods: FxHashSet::default(),
					};

					if let Err(msg) = reg(entry.insert(tyfuns)) {
						sum.add(msg);
						continue;
					};
				}
			}
		}

		Ok(type_impls)
	}
}
