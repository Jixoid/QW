// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


pub mod file;
pub mod line_index;
pub mod vfs;

pub use file::{FileId, VfsFile};
pub use line_index::{LineCol, LineIndex};
pub use vfs::Vfs;
