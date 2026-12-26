//! [`covering`]: a small part of a grid in which every pair of settings that
//! meets in the whole still meets.
//!
//! A grid that asks an oracle about every cell can take minutes. Most defects
//! it finds need one setting, or two together, so the ordinary suite can run a
//! covering part of it, and an ignored sweep the whole.

use std::collections::HashSet;

/// Two settings, each a dimension and its value there.
type Pair = ((usize, usize), (usize, usize));

/// The pairs of settings of `cell`.
fn pairs(cell: &[usize]) -> impl Iterator<Item = Pair> + '_ {
    let settings = || cell.iter().copied().enumerate();
    settings().flat_map(move |a| settings().skip(a.0 + 1).map(move |b| (a, b)))
}

/// The indices, in order, of some of `cells`, such that any two settings that
/// some cell holds together are held together by one of these.
///
/// A cell is its settings, one for each dimension, and every cell has as many.
/// The choice depends on `cells` alone. It is greedy: the cells that add most
/// pairs are taken first, so it is small, and not the smallest.
pub fn covering(cells: &[Vec<usize>]) -> Vec<usize> {
    let mut met: HashSet<Pair> = HashSet::new();
    let mut chosen = Vec::new();
    let mut left: Vec<usize> = (0..cells.len()).collect();
    // Neighbouring cells differ in one setting, so they are visited far apart.
    left.sort_by_key(|&i| (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let most = cells
        .iter()
        .map(|cell| pairs(cell).count())
        .max()
        .unwrap_or(0);
    for enough in (1..=most).rev() {
        left.retain(|&i| {
            let new = pairs(&cells[i]).filter(|pair| !met.contains(pair)).count();
            if new >= enough {
                met.extend(pairs(&cells[i]));
                chosen.push(i);
            }
            // What it adds only shrinks.
            0 < new && new < enough
        });
    }
    chosen.sort_unstable();
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn met(cells: &[Vec<usize>], chosen: &[usize]) -> HashSet<Pair> {
        chosen.iter().flat_map(|&i| pairs(&cells[i])).collect()
    }

    /// Every cell of a grid of `sizes` that `keep` keeps.
    fn grid(sizes: &[usize], keep: impl Fn(&[usize]) -> bool) -> Vec<Vec<usize>> {
        let mut cells = vec![Vec::new()];
        for &size in sizes {
            cells = cells
                .into_iter()
                .flat_map(|cell: Vec<usize>| {
                    (0..size).map(move |v| cell.iter().copied().chain([v]).collect())
                })
                .collect();
        }
        cells.retain(|cell| keep(cell));
        cells
    }

    /// Over grids of every small shape, whole and with holes: no pair the
    /// whole holds is missed, and no cell is chosen twice.
    #[test]
    fn every_pair_of_settings_that_meets_is_kept() {
        for sizes in grid(&[4, 4, 4, 4], |_| true) {
            let sizes: Vec<usize> = sizes.iter().map(|n| n + 1).collect();
            for holes in [1, 3, 5] {
                let cells = grid(&sizes, |cell| {
                    holes == 1 || !cell.iter().sum::<usize>().is_multiple_of(holes)
                });
                let chosen = covering(&cells);
                let all: Vec<usize> = (0..cells.len()).collect();
                assert_eq!(met(&cells, &chosen), met(&cells, &all), "{sizes:?} {holes}");
                assert!(chosen.is_sorted_by(|a, b| a < b), "{chosen:?}");
            }
        }
    }

    /// It is small: no part can hold fewer cells than the two largest
    /// dimensions have pairs, and this is within half as many again.
    #[test]
    fn a_covering_part_is_near_the_smallest() {
        let cells = grid(&[20, 12, 6, 5, 4], |_| true);
        let chosen = covering(&cells);
        assert!((240..=360).contains(&chosen.len()), "{}", chosen.len());
    }

    #[test]
    fn a_grid_of_no_cells_or_no_pairs_has_no_covering_part() {
        assert_eq!(covering(&[]), Vec::<usize>::new());
        assert_eq!(covering(&[vec![0], vec![1]]), Vec::<usize>::new());
    }
}
