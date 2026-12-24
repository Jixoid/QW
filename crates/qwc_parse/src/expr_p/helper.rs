// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{BinaryOp, UnaryOp};
use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_lexer::{Lexer, WK};


// Helper
pub fn get_infix_bp(op: WK) -> Option<(u8, u8)> {
	use WK::*;

	match op {
		// Assign, Exchange
		Eq | ArrowLeft => Some((11, 10)),

		// Combinated Assign
		Lt2Eq | Gt2Eq | AmpEq | PipeEq | CaretEq | Amp2Eq | Pipe2Eq | Caret2Eq | AddEq | SubEq
		| MulEq | DivEq | RemEq => Some((11, 10)),

		// The value of what is absent (a else b else c)
		Else => Some((13, 12)),

		// Pipe Stream (a -> b -> c)
		ArrowRight => Some((15, 16)),

		// Logical (bool only)
		Pipe2 => Some((20, 21)),
		Caret2 => Some((22, 23)),
		Amp2 => Some((24, 25)),

		// Equality & Overlap/Intersect
		Eq2 | BangEq | GtLt | GtEqLt => Some((30, 31)),

		// Size Comparisons
		Lt | Gt | LtEq | GtEq => Some((35, 36)),

		// Range
		Dot2 | Dot2Eq => Some((40, 41)),

		// Bitwise (higher than ==, <, >)
		Pipe => Some((45, 46)),
		Caret => Some((47, 48)),
		Amp => Some((49, 50)),

		// Shift
		Lt2 | Gt2 => Some((52, 53)),

		// Arithmetic
		Add | Sub | AddPipe | SubPipe => Some((60, 61)),
		Mul | Div | Rem | MulPipe => Some((70, 71)),

		_ => None,
	}
}

pub fn parse_unary_op(lex: &mut Lexer, sum: &mut Summary, op: WK) -> Status<UnaryOp> {
	let it = match op {
		// Prefix
		WK::Sub => UnaryOp::Neg,
		WK::Add => UnaryOp::Poz,
		WK::Bang => UnaryOp::Not,

		// Postfix
		WK::Question => UnaryOp::Try,
		WK::Bang2 => UnaryOp::Unwrap,
		WK::Caret => UnaryOp::Deref,

		WK::Amp => {
			let ism = lex.peek(sum)?.kind() == WK::Uniq;

			if ism {
				lex.bump(sum)?
			}

			UnaryOp::Ref {
				ism,
				poly_mut: false,
				view: None,
			}
		}

		_ => unreachable!("Unknown unary operator: {:?}", op),
	};

	Success(it)
}

pub fn parse_binary_op(op: WK) -> BinOp {
	match op {
		// Arithmetic
		WK::Add => BinOp::Bin(BinaryOp::Add),
		WK::Sub => BinOp::Bin(BinaryOp::Sub),
		WK::Mul => BinOp::Bin(BinaryOp::Mul),
		WK::Div => BinOp::Bin(BinaryOp::Div),
		WK::Rem => BinOp::Bin(BinaryOp::Rem),

		WK::AddPipe => BinOp::Bin(BinaryOp::AddSat),
		WK::SubPipe => BinOp::Bin(BinaryOp::SubSat),
		WK::MulPipe => BinOp::Bin(BinaryOp::MulSat),

		WK::AddEq => BinOp::AssignOp(BinaryOp::Add),
		WK::SubEq => BinOp::AssignOp(BinaryOp::Sub),
		WK::MulEq => BinOp::AssignOp(BinaryOp::Mul),
		WK::DivEq => BinOp::AssignOp(BinaryOp::Div),
		WK::RemEq => BinOp::AssignOp(BinaryOp::Rem),

		// Shift
		WK::Lt2 => BinOp::Bin(BinaryOp::Shl),
		WK::Gt2 => BinOp::Bin(BinaryOp::Shr),

		WK::Lt2Eq => BinOp::AssignOp(BinaryOp::Shl),
		WK::Gt2Eq => BinOp::AssignOp(BinaryOp::Shr),

		// Comparison
		WK::Eq2 => BinOp::Bin(BinaryOp::Eq),
		WK::BangEq => BinOp::Bin(BinaryOp::Ne),

		WK::Lt => BinOp::Bin(BinaryOp::Lt),
		WK::Gt => BinOp::Bin(BinaryOp::Gt),
		WK::LtEq => BinOp::Bin(BinaryOp::LtEq),
		WK::GtEq => BinOp::Bin(BinaryOp::GtEq),

		// Bitwise
		WK::Amp => BinOp::Bin(BinaryOp::BitAnd),
		WK::Pipe => BinOp::Bin(BinaryOp::BitOr),
		WK::Caret => BinOp::Bin(BinaryOp::BitXor),

		WK::AmpEq => BinOp::AssignOp(BinaryOp::BitAnd),
		WK::PipeEq => BinOp::AssignOp(BinaryOp::BitOr),
		WK::CaretEq => BinOp::AssignOp(BinaryOp::BitXor),

		// Logical
		WK::Amp2 => BinOp::Bin(BinaryOp::And),
		WK::Pipe2 => BinOp::Bin(BinaryOp::Or),
		WK::Caret2 => BinOp::Bin(BinaryOp::Xor),

		WK::Amp2Eq => BinOp::AssignOp(BinaryOp::And),
		WK::Pipe2Eq => BinOp::AssignOp(BinaryOp::Or),
		WK::Caret2Eq => BinOp::AssignOp(BinaryOp::Xor),

		// Pipe
		WK::ArrowRight => BinOp::Bin(BinaryOp::Pipe),

		// Overlap / Intersect
		WK::GtLt => BinOp::Bin(BinaryOp::Overlap),
		WK::GtEqLt => BinOp::Bin(BinaryOp::Intersect),

		// Range
		WK::Dot2 => BinOp::Bin(BinaryOp::Range),
		WK::Dot2Eq => BinOp::Bin(BinaryOp::RangeEq),

		// Special
		WK::Eq => BinOp::Assign,
		WK::ArrowLeft => BinOp::Exchange,
		WK::Else => BinOp::Else,

		_ => unreachable!("unknown binary operator: {:?}", op),
	}
}


pub enum BinOp {
	Bin(BinaryOp),
	AssignOp(BinaryOp),
	Assign,
	Exchange,
	Else,
}
