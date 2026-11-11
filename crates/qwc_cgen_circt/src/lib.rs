/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


mod adapter;
mod cgen;
mod inst_p;
mod symb_p;

use symb_p::SymbLow;
use inst_p::InstLow;
pub use cgen::GenCIRCT as Gen;
