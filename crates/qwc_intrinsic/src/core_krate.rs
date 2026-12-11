// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use qwc_arena::Files;
use qwc_ast as ast;
use qwc_diagnostic::{Message, Summary, msg::FOLDER_X_NOT_FOUND};
use qwc_hir::{CID, Deps};
use qwc_hir_gen::HGen;
use qwc_parse::Parse;
use qwc_resolve::{ExportMap, ScopeCollector};
use qwc_string_interner::StrInterner;
use qwc_target::DialectOption;

use crate::Intrinsic;


/// The `core` library, compiled from its QW source before every crate that uses it.
pub struct CoreKrate {
	pub cid: CID,
	pub exp: ExportMap,
}

impl CoreKrate {
	pub fn build(
		deps: &mut Deps,
		sin: &mut StrInterner,
		far: &mut Files,
		cfg: &ast::CfgCtx,
		dialect: DialectOption,
	) -> Result<Self, Summary> {
		let dir = qwc_deps::DefaultDep::find("core").map_err(Self::not_found)?;
		Self::build_from(&dir, deps, sin, far, cfg, dialect)
	}

	pub fn build_from(
		dir: &Path,
		deps: &mut Deps,
		sin: &mut StrInterner,
		far: &mut Files,
		cfg: &ast::CfgCtx,
		dialect: DialectOption,
	) -> Result<Self, Summary> {
		let entry = dir.join("src/lib.qw");
		if !entry.is_file() {
			return Err(Self::not_found(entry.to_string_lossy().into_owned()));
		}

		let mut src = ast::Krate::default();
		let root_path = src.push(ast::DefPath::Root(sin.sid_core()));
		let (root, mut sum) = Parse::read_tree(&entry, root_path, &mut src, sin, far, cfg);
		let root = src.push(root);
		src.set_root(root);
		if sum.sumerr() > 0 {
			return Err(sum);
		}

		let (scp, implst) = ScopeCollector::collect(&src, sin, &[])?;
		let (cid, hsum) = HGen::low(&src, sin, far, &scp, implst, &[], deps, dialect);
		sum += hsum;
		let Some(cid) = cid.filter(|_| sum.sumerr() == 0) else {
			return Err(sum);
		};

		let prims = *deps.prims().unwrap();
		Intrinsic::extend(deps.get_mut(cid), sin, &prims, cfg.triple.0);

		let exp = ExportMap::visit(deps.get(cid), deps, sin)?;

		Ok(Self { cid, exp })
	}

	fn not_found(what: String) -> Summary {
		let mut sum = Summary::new();
		sum.add(Message::error_nopos(FOLDER_X_NOT_FOUND.args(&[&what])));
		sum
	}
}
