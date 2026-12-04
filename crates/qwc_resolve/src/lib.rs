// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod collect_exp;
mod collect_scp;
pub mod dump_exp;
pub mod dump_scp;
mod export;
pub mod imod;
mod local;
mod resolve;
mod scope;

pub mod import;

pub use scope::{
	Scope, ScopeMap, ScopeKind, ScopeKindAst, ScopeKindHir, ImportDef, ImportSegment, ImportStatus,
	InsertResult,
};
pub use export::{Export, ExportMap, ExportKind};
pub use resolve::{Resolver, LookupResult};
pub use local::{LocalVarInfo, LocalScopeManager};
pub use dump_exp as dupm_exp;
pub use import::resolve_imports;
pub use imod::Imod;
pub use collect_scp::{ScopeCollector, ImplFor};
