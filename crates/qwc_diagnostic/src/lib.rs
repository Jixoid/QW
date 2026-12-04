// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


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
