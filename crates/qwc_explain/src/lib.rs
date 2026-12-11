// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use owo_colors::OwoColorize;

use qwc_arena::Files;
use qwc_ast::{self as ast, PushOkApi};
use qwc_hir::self as hir;
use qwc_diagnostic::msg::*;
use qwc_hir_gen::HGen;
use qwc_intrinsic::CoreKrate;
use qwc_parse::Parse;
use qwc_resolve::{Imod, ScopeCollector};
use qwc_string_interner::StrInterner;
use qwc_target::DialectOption;


fn test_code(file: &str) {
	let ast = &mut ast::Krate::default();
	let sin = &mut StrInterner::default();
	let sid = sin.sid("test");
	let far = &mut Files::default();
	let fi = {
		let fid = far.add_buffer(Path::new("test.qw"), file.to_string().into_bytes());
		far.get(fid)
	};


	// Parse
	let root_path = ast.push(ast::DefPath::Root(sid));
	let (pos, rng, sum) = Parse::parse(ast, root_path, sin, far, fi);
	let root = ast::Item {
		pos,
		vis: ast::Visibility::Inherited,
		name: None,
		kind: ast::ItemKind::Krate(rng),
		path: root_path,
	}
	.push(ast);

	ast.set_root(root);


	// Write
	println!();
	println!("{}", ast::Dump { cre: ast, far, sin });
	println!();

	if !sum.is_empty() {
		for msg in &sum {
			println!("{}", msg.display_human(far));
		}
		println!("{}", sum);

		return;
	}


	// Layout


	// Core & Imods
	let mut deps = hir::Deps::default();
	let cfg = ast::CfgCtx::new(qwc_target::Triple::host());
	let core = match CoreKrate::build(&mut deps, sin, far, &cfg, DialectOption::empty()) {
		Ok(core) => core,
		Err(sum) => {
			for msg in &sum {
				println!("{}", msg.display_human(far));
			}
			return;
		}
	};
	let imods = [Imod::new(sin.sid_core(), &core.exp)];
	let imod_cids = [core.cid];


	// Scope
	let (scp, implst) = ScopeCollector::collect(ast, sin, &imods)
		.map_err(|_| ())
		.unwrap();


	// HGen
	let (_hir, sum) = HGen::low(
		ast,
		sin,
		far,
		&scp,
		implst,
		&imod_cids,
		&mut deps,
		DialectOption::empty(),
	);

	if !sum.is_empty() {
		for msg in &sum {
			println!("{}", msg.display_human(far));
		}
		println!("{}", sum);
	}
}


pub fn explain(code: String) {
	let trimmed = code.trim().trim_start_matches(['E', 'e']);
	let code = match u16::from_str_radix(trimmed, 16) {
		Ok(v) => v,
		Err(_) => {
			eprintln!(
				"{}{} {} is not a valid error code",
				"error".red().bold(),
				":".bright_black(),
				code
			);
			return;
		}
	};


	if MUTUALLY_CONTRADICTORY_DEFINITIONS.code().unwrap() == code {
		println!(
			"This error indicates that the specified properties are incompatible with each other."
		);

		test_code(
			r#"
  ![import, export]
  fun test() {}
"#,
		);
	} else if MISMATCHED_TYPES.code().unwrap() == code {
		println!(
			"This error occurs when a different type is assigned or given than the expected type."
		);

		test_code(
			r#"
  use core::types::*;

  ![entry]
  pub fun main() {
    let a: i32 = 1.0;
  }
"#,
		);
	} else {
		eprintln!(
			"{}{} E{:04x} is not a valid error code",
			"error".red().bold(),
			":".bright_black(),
			code
		)
	}
}
