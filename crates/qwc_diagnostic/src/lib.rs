/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


#![feature(try_trait_v2)]
#![feature(try_trait_v2_residual)]

mod collect;
mod diag;
mod display;
mod ice;
pub mod msg;
mod poit;
mod span;
mod sum;

pub use span::Span;
pub use poit::Poit;
pub use ice::*;
pub use sum::*;
pub use diag::*;
pub use collect::{Status, Status::Fail, Status::Success, StatusApi, StatusApi2, CollectOrErrors};
