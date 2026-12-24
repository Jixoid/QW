// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use qwc_arena::Files;
use qwc_diagnostic::Span;
use qwc_lexer::Lexer;

use qwc_fmt::{Formatter, Refusal};


fn format(text: &str) -> String {
	match Formatter::format(text) {
		Ok(out) => out,
		Err(Refusal::Broken(messages)) => panic!("{}\n{text}", messages.join("\n")),
		Err(Refusal::Changed) => panic!("not the same code:\n{text}"),
	}
}

/// Holds that `text` becomes `want`, and that `want` stays as it is.
#[track_caller]
fn becomes(text: &str, want: &str) {
	let got = format(text);
	assert!(got == want, "got:\n{got}\nwant:\n{want}");
	let again = format(want);
	assert!(again == want, "the second time:\n{again}");
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
	for entry in std::fs::read_dir(dir).unwrap() {
		let path = entry.unwrap().path();
		if path.is_dir() && !path.ends_with("build") {
			files(&path, out);
		} else if path.extension().is_some_and(|it| it == "qw") {
			out.push(path);
		}
	}
}

/// The libraries, the test programs and those written in the end-to-end tests.
fn programs() -> Vec<String> {
	let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
	let mut paths = vec![];
	for dir in ["libs/core", "libs/std", "libs/sys", "crates/qwc_cli/tests"] {
		files(&root.join(dir), &mut paths);
	}
	assert!(paths.len() > 80);
	let mut out: Vec<_> = paths.iter().map(|path| std::fs::read_to_string(path).unwrap()).collect();

	let tests = std::fs::read_to_string(root.join("crates/qwc_cli/tests/e2e.rs")).unwrap();
	let raw = tests.split("r#\"").skip(1).filter_map(|rest| rest.split("\"#").next());
	out.extend(raw.map(str::to_string));
	assert!(out.len() > 300);
	out.retain(|text| !matches!(Formatter::format(text), Err(Refusal::Broken(_))));
	assert!(out.len() > 250, "{}", out.len());
	out
}

/// Runs `check` on every program, on all cores.
fn on_programs(check: impl Fn(&str) + Sync) {
	let programs = programs();
	let next = AtomicUsize::new(0);
	let cores = std::thread::available_parallelism().map_or(1, |it| it.get());
	std::thread::scope(|scope| {
		for _ in 0..cores {
			scope.spawn(|| {
				while let Some(text) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
					check(text);
				}
			});
		}
	});
}

/// The words of `text` without comments, or None if it has any.
fn words(text: &str) -> Option<Vec<&str>> {
	let mut far = Files::default();
	let fid = far.add_buffer(Path::new("<text>"), text.as_bytes().to_vec());
	let mut lex = Lexer::new(far.get(fid));
	let mut out = vec![];
	let mut last = 0;
	while let Some(word) = lex.get_safe() {
		let rng = Span::from(word).range();
		if text[last..rng.start].contains('/') {
			return None;
		}
		last = rng.end;
		out.push(&text[rng]);
	}
	Some(out)
}


#[test]
fn every_program_keeps_its_code_and_settles() {
	for text in programs() {
		let once = format(&text);
		let twice = format(&once);
		assert!(once == twice, "once:\n{once}\ntwice:\n{twice}");
	}
}

#[test]
fn the_libraries_are_in_the_style() {
	let libs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs");
	let mut paths = vec![];
	for lib in ["core", "std", "sys"] {
		files(&libs.join(lib), &mut paths);
	}
	for path in paths {
		let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
		assert!(format(&text) == text, "run `qw fmt libs` for {}", path.display());
	}
}

#[test]
fn lines_are_not_too_long() {
	for text in programs() {
		for line in format(&text).lines() {
			let width: usize = line.chars().map(|c| if c == '\t' { 2 } else { 1 }).sum();
			let can_break = line.trim_start().matches([' ', '(']).count() > 0;
			let is_text = line.contains("//") || line.contains('"');
			assert!(width <= Formatter::WIDTH || !can_break || is_text, "{line}");
		}
	}
}

#[test]
fn any_spacing_is_understood() {
	on_programs(|text| {
		let Some(words) = words(text) else {
			return;
		};
		for between in [" ", "\n", "\n\n\n\n", "\t \r\n"] {
			let once = format(&words.join(between));
			let twice = format(&once);
			assert!(once == twice, "once:\n{once}\ntwice:\n{twice}");
		}
	});
}

#[test]
fn comments_stay_wherever_they_are() {
	on_programs(|text| {
		let Some(words) = words(text) else {
			return;
		};
		for comment in [" /* c */ ", " // c\n", "\n// c\n", "\n/* c\n c */\n", " /* c */\n"] {
			for step in [1, 3, 7] {
				let mut mixed = String::new();
				for (idx, word) in words.iter().enumerate() {
					mixed += word;
					mixed += if idx % step == 0 { comment } else { " " };
				}
				let once = format(&mixed);
				let twice = format(&once);
				assert!(once == twice, "of:\n{mixed}\nonce:\n{once}\ntwice:\n{twice}");
			}
		}
	});
}


#[test]
fn signs_and_spaces() {
	becomes(
		"use a :: { b,c as d , * } ;\nfun  f( a:i32,b : & uniq [ T ],?on:bool )->?i32{ret - a+b [ 0 ]*! c;}\n",
		"use a::{b, c as d, *};\nfun f(a: i32, b: &uniq [T], ?on: bool) -> ?i32 { ret -a + b[0] * !c; }\n",
	);
	becomes(
		"fun f(){ let a=x . & uniq ;let b=y.^ . z?;g::< T,4 >(a!!,0 .. n) ; let c = ! ! a; }",
		"fun f() { let a = x.&uniq; let b = y.^.z?; g::<T, 4>(a!!, 0..n); let c = ! !a; }\n",
	);
	becomes(
		"fun f( &{a,uniq b}self , v:[ f32*4 ],w:&:1 [T] , r:<T!E>)->! { let g=|a,b:T|a<b;h(||1) }",
		"fun f(&{a, uniq b} self, v: [f32 * 4], w: &:1 [T], r: <T ! E>) -> ! { let g = |a, b: T| a < b; h(|| 1) }\n"
			.replace("{ let g", "{\n\tlet g").replace("< b; h", "< b;\n\th").replace("1) }", "1)\n}").as_str(),
	);
	becomes(
		"fun f() { let a = b>c||b<c&&b>=c; a = b>>c<<d; a>>=1; let v:Vec<Vec<T>>=x; }",
		"fun f() { let a = b > c || b < c && b >= c; a = b >> c << d; a >>= 1; let v: Vec<Vec<T>> = x; }\n",
	);
	becomes("let a : &.x T=b as^ mut U ;\n", "let a: &.x T = b as ^mut U;\n");
}

#[test]
fn blocks_and_lines() {
	becomes(
		"\n\nstruct A{a:i32;b:i32;}struct B{\na:i32;}\n\n\n\n\nfun f(){\n\na();\n\n\n\nb();\n\n}",
		"struct A { a: i32; b: i32; }\nstruct B {\n\ta: i32;\n}\n\n\nfun f() {\n\ta();\n\n\tb();\n}\n",
	);
	becomes(
		"fun f() {\n  if a { b } else {\n c }\n  match x { 1=>a, _=>b }\n  match x {\n 1=>a, _=>{} }\n}",
		"fun f() {\n\tif a {\n\t\tb\n\t} else {\n\t\tc\n\t}\n\tmatch x { 1 => a, _ => b }\n\tmatch x {\n\t\t1 => a,\n\t\t_ => {},\n\t}\n}\n",
	);
	becomes(
		"![C]\npub fun a();\n![D] pub fun b();\npub:\nfun c();",
		"![C]\npub fun a();\n![D]\npub fun b();\npub:\nfun c();\n",
	);
}

#[test]
fn chains_of_if() {
	becomes(
		"fun f() -> i32 { let x = if a {1}else   if b { 2 } else {3}; x }",
		"fun f() -> i32 { let x = if a { 1 } else if b { 2 } else { 3 }; x }\n",
	);
	becomes(
		"fun f() {\n if a { b }\n else if c { d } else {\n e }\n}",
		"fun f() {\n\tif a {\n\t\tb\n\t} else if c {\n\t\td\n\t} else {\n\t\te\n\t}\n}\n",
	);
}

#[test]
fn attributes_have_their_own_line() {
	becomes(
		"![a] ![b(c)] pub fun f(![loc = 0] x: T) -> ![loc = 1] T { x }",
		"![a]\n![b(c)]\npub fun f(![loc = 0] x: T) -> ![loc = 1] T { x }\n",
	);
	becomes(
		"struct S { ![a] x: T; y: T; }\nvariant V { ![a] A, B(T) }",
		"struct S {\n\t![a]\n\tx: T;\n\ty: T;\n}\nvariant V {\n\t![a]\n\tA,\n\tB(T),\n}\n",
	);
	becomes(
		"generic<T> ![a] fun f();\n![a] /* c */ fun g();\n![a] // c\nfun h();",
		"generic<T>\n![a]\nfun f();\n![a] /* c */\nfun g();\n![a] // c\nfun h();\n",
	);
}

#[test]
fn attributes_after_a_block() {
	becomes(
		"mod m { fun a() {} ![D] fun b() {} ![E] fun c(); }",
		"mod m {\n\tfun a() {}\n\t![D]\n\tfun b() {}\n\t![E]\n\tfun c();\n}\n",
	);
}

#[test]
fn values_of_cases_are_aligned() {
	becomes(
		"enum E: u8 {\nA=1, // one\nLong = 2, B, Mid=1+2 }",
		"enum E: u8 {\n\tA    = 1, // one\n\tLong = 2,\n\tB,\n\tMid  = 1 + 2,\n}\n",
	);
	becomes("flags F { A = 1, Long = 2 }", "flags F { A = 1, Long = 2 }\n");
}

#[test]
fn long_code_breaks() {
	let name = "a_rather_long_name_of_a_thing";
	becomes(
		&format!("fun f() {{\nlet x = call({name}, {name}, {name}, {name});\n}}"),
		&format!(
			"fun f() {{\n\tlet x = call(\n\t\t{name},\n\t\t{name},\n\t\t{name},\n\t\t{name},\n\t);\n}}\n"
		),
	);
	becomes(
		&format!("fun f() {{\nif {name} && {name} || {name} && {name} {{ a(); }}\n}}"),
		&format!(
			"fun f() {{\n\tif {name} && {name}\n\t\t|| {name} && {name}\n\t{{\n\t\ta();\n\t}}\n}}\n"
		),
	);
	becomes(
		&format!("fun f() {{\nlet x = {name}.first({name}).second({name}).third();\n}}"),
		&format!(
			"fun f() {{\n\tlet x = {name}\n\t\t.first({name})\n\t\t.second({name})\n\t\t.third();\n}}\n"
		),
	);
	becomes(
		&format!("generic<T, U> reqs T: {name}, U: {name} + {name} + {name} {{ fun f(); }}"),
		&format!(
			"generic<T, U> reqs\n\tT: {name},\n\tU: {name} + {name} + {name},\n{{\n\tfun f();\n}}\n"
		),
	);
}

#[test]
fn comments_find_their_place() {
	becomes(
		"// top\n\n\n\n// two\nfun f() { // here\na(); // after\n// own\nb(1, // one\n2);\n// last\n}\n// end",
		"// top\n\n\n// two\nfun f() { // here\n\ta(); // after\n\t// own\n\tb(\n\t\t1, // one\n\t\t2,\n\t);\n\t// last\n}\n// end\n",
	);
	becomes("  // only\n", "// only\n");
	becomes("", "");
}

#[test]
fn a_comma_that_means_something_stays() {
	becomes("fun f() { (a,) }", "fun f() { (a,) }\n");
	becomes("fun f() { g((a), [1,2,],) }", "fun f() { g((a), [1, 2]) }\n");
}

#[test]
fn broken_code_is_left() {
	assert!(matches!(Formatter::format("fun f( {"), Err(Refusal::Broken(_))));
	assert!(matches!(Formatter::format("fun f() { \"a }"), Err(Refusal::Broken(_))));
}

#[test]
fn patterns_and_conditions() {
	becomes(
		"fun f() {\nif  let  Some(x)=o&&x>1{a();}else if let 1|2=n{b();}\nwhile let Some( y )=o{}\nlet Some(z)=o  else{ret;};\nlet w=o  else  5;\nlet P{x,y:_,..}=P{x,y:2,..p};\nfor i in 0..=5{}\n}",
		"fun f() {\n\tif let Some(x) = o && x > 1 { a(); } else if let 1 | 2 = n { b(); }\n\twhile let Some(y) = o {}\n\tlet Some(z) = o else { ret; };\n\tlet w = o else 5;\n\tlet P { x, y: _, .. } = P { x, y: 2, ..p };\n\tfor i in 0..=5 {}\n}\n",
	);
	// The `,` after a block is added.
	becomes(
		"fun f() { match o {\nSome(1..=3)|None=>{a();}Some(n)if n>4&&let Some(k)=m=>k,_=>{}}\n}",
		"fun f() {\n\tmatch o {\n\t\tSome(1..=3) | None => { a(); },\n\t\tSome(n) if n > 4 && let Some(k) = m => k,\n\t\t_ => {},\n\t}\n}\n",
	);
}

#[test]
fn values_of_types_and_fields() {
	becomes(
		"struct S{a:i32=1;let K:S=S{a:2};} trait T{let X:i32;let Y:i32=S{a:3}.a;}\nimpl S:T{let X:i32=if true{1}else{2};}",
		"struct S { a: i32 = 1; let K: S = S { a: 2 }; }\ntrait T { let X: i32; let Y: i32 = S { a: 3 }.a; }\nimpl S: T { let X: i32 = if true { 1 } else { 2 }; }\n",
	);
}
