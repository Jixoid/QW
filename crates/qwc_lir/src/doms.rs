// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


/// Which blocks every way to a block goes through.
pub struct Doms {
	/// The blocks that can be reached, each after the ones that dominate it.
	pub order: Vec<usize>,
	/// The closest dominator of each block; its own for the entry.
	pub above: Vec<Option<usize>>,
	rank: Vec<usize>,
}

impl Doms {
	/// `next` gives the blocks each block leads to; the first is the entry.
	pub fn new(next: &[Vec<usize>]) -> Self {
		let mut seen = vec![false; next.len()];
		let mut order = vec![];
		let mut stack = vec![(0, 0)];
		seen[0] = true;
		while let Some((at, step)) = stack.pop() {
			match next[at].get(step) {
				Some(&to) => {
					stack.push((at, step + 1));
					if !std::mem::replace(&mut seen[to], true) {
						stack.push((to, 0));
					}
				}
				None => order.push(at),
			}
		}
		order.reverse();

		let mut rank = vec![usize::MAX; next.len()];
		for (pos, &at) in order.iter().enumerate() {
			rank[at] = pos;
		}
		let mut before = vec![vec![]; next.len()];
		for &at in &order {
			for &to in &next[at] {
				before[to].push(at);
			}
		}
		let mut this = Self {
			order,
			above: vec![None; next.len()],
			rank,
		};
		this.above[0] = Some(0);
		let mut changed = true;
		while changed {
			changed = false;
			for pos in 1..this.order.len() {
				let at = this.order[pos];
				let known = before[at].iter().filter(|&&it| this.above[it].is_some());
				let above = known.copied().reduce(|a, b| this.meet(a, b));
				if this.above[at] != above {
					this.above[at] = above;
					changed = true;
				}
			}
		}
		this
	}

	fn meet(&self, mut a: usize, mut b: usize) -> usize {
		while a != b {
			while self.rank[a] > self.rank[b] {
				a = self.above[a].unwrap();
			}
			while self.rank[b] > self.rank[a] {
				b = self.above[b].unwrap();
			}
		}
		a
	}

	/// Whether every way to `b` goes through `a`.
	pub fn dominates(&self, a: usize, b: usize) -> bool {
		if self.rank[a] == usize::MAX || self.rank[b] == usize::MAX {
			return false;
		}
		let mut at = b;
		while self.rank[at] > self.rank[a] {
			at = self.above[at].unwrap();
		}
		at == a
	}
}
