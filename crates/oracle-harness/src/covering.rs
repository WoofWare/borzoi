//! Choose a small part of a grid of test cases in which every two settings that
//! occur together still do ([`covering`]).
//!
//! It can take minutes to ask an oracle about every case of a grid. Most bugs
//! need only one or two particular settings, so the ordinary suite can run the
//! small part, and an ignored sweep can run them all.

use std::collections::HashSet;

/// Two settings of a case. Each is a dimension and its value.
type Pair = ((usize, usize), (usize, usize));

/// Every pair of settings in `cell`.
fn pairs(cell: &[usize]) -> impl Iterator<Item = Pair> + '_ {
    let settings = || cell.iter().copied().enumerate();
    settings().flat_map(move |a| settings().skip(a.0 + 1).map(move |b| (a, b)))
}

/// The indices of some of `cells`, in order, chosen so that any two settings
/// that occur together in `cells` occur together in one of the chosen.
///
/// A cell is a list of settings, one for each dimension. All cells must have
/// the same number of them. The same `cells` always give the same choice. We
/// take the cells that add the most new pairs first, so the result is small,
/// but it may not be the smallest possible.
pub fn covering(cells: &[Vec<usize>]) -> Vec<usize> {
    let mut met: HashSet<Pair> = HashSet::new();
    let mut chosen = Vec::new();
    let mut left: Vec<usize> = (0..cells.len()).collect();
    // Cells next to each other differ in only one setting, so we visit cells
    // that are far apart.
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
            // The number of new pairs that a cell adds never grows.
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

    /// The cells of a grid of `sizes` that `keep` accepts.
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

    /// Check grids of every small shape, with and without missing cells: the
    /// part has every pair that the grid has, and no cell twice.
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

    /// Check that the part is small. It can't be smaller than the number of
    /// pairs in the two largest dimensions, and it must be at most half as
    /// large again.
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
