// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod adapter;
mod cgen;
mod inst_p;
mod symb_p;

use symb_p::SymbLow;
use inst_p::InstLow;
pub use cgen::GenCIRCT as Gen;
