use std::collections::{HashMap, HashSet};

/// Matches Python's `difflib.SequenceMatcher(None, a, b).ratio()`.
pub fn sequence_ratio(a: &str, b: &str) -> f64 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let total = a_chars.len() + b_chars.len();
    if total == 0 {
        return 1.0;
    }
    let b2j = build_b2j(&b_chars);
    let matches = count_matching_chars(&a_chars, &b_chars, &b2j);
    (2.0 * matches as f64) / (total as f64)
}

/// Matches Python's `difflib.get_close_matches(word, possibilities, n, cutoff)`.
pub fn get_close_matches<'a>(
    word: &str,
    possibilities: &[&'a str],
    n: usize,
    cutoff: f64,
) -> Vec<&'a str> {
    if n == 0 {
        return Vec::new();
    }
    let a_chars: Vec<char> = word.chars().collect();
    let mut scored: Vec<(f64, usize, &'a str)> = Vec::new();

    for (idx, &cand) in possibilities.iter().enumerate() {
        let b_chars: Vec<char> = cand.chars().collect();
        let total = a_chars.len() + b_chars.len();
        if total == 0 {
            if 1.0 >= cutoff {
                scored.push((1.0, idx, cand));
            }
            continue;
        }
        let upper = (2.0 * a_chars.len().min(b_chars.len()) as f64) / (total as f64);
        if upper < cutoff {
            continue;
        }
        let b2j = build_b2j(&b_chars);
        let matches = count_matching_chars(&a_chars, &b_chars, &b2j);
        let ratio = (2.0 * matches as f64) / (total as f64);
        if ratio >= cutoff {
            scored.push((ratio, idx, cand));
        }
    }

    // Python's heapq.nlargest(n, result) on (score, x) breaks ties by x descending,
    // then reverses. Sorting by score desc, then cand desc reproduces that order.
    scored.sort_by(|lhs, rhs| {
        rhs.0
            .total_cmp(&lhs.0)
            .then_with(|| rhs.2.cmp(lhs.2))
            .then_with(|| rhs.1.cmp(&lhs.1))
    });
    scored.truncate(n);
    scored.into_iter().map(|(_, _, cand)| cand).collect()
}

fn build_b2j(b: &[char]) -> HashMap<char, Vec<usize>> {
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (idx, &ch) in b.iter().enumerate() {
        b2j.entry(ch).or_default().push(idx);
    }
    // Python's autojunk heuristic activates when len(b) >= 200.
    let n = b.len();
    if n >= 200 {
        let threshold = n / 100 + 1;
        let popular: HashSet<char> = b2j
            .iter()
            .filter_map(|(&ch, idxs)| (idxs.len() > threshold).then_some(ch))
            .collect();
        for ch in popular {
            b2j.remove(&ch);
        }
    }
    b2j
}

fn find_longest_match(
    a: &[char],
    b: &[char],
    b2j: &HashMap<char, Vec<usize>>,
    alo: usize,
    ahi: usize,
    blo: usize,
    bhi: usize,
) -> (usize, usize, usize) {
    let (mut best_i, mut best_j, mut best_size) = (alo, blo, 0usize);
    let mut j2len: HashMap<usize, usize> = HashMap::new();

    for (i, ch) in a.iter().enumerate().take(ahi).skip(alo) {
        let mut new_j2len: HashMap<usize, usize> = HashMap::new();
        if let Some(positions) = b2j.get(ch) {
            for &j in positions {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j
                    .checked_sub(1)
                    .and_then(|prev| j2len.get(&prev).copied())
                    .unwrap_or(0)
                    + 1;
                new_j2len.insert(j, k);
                if k > best_size {
                    best_i = i + 1 - k;
                    best_j = j + 1 - k;
                    best_size = k;
                }
            }
        }
        j2len = new_j2len;
    }

    while best_i > alo && best_j > blo && a[best_i - 1] == b[best_j - 1] {
        best_i -= 1;
        best_j -= 1;
        best_size += 1;
    }
    while best_i + best_size < ahi
        && best_j + best_size < bhi
        && a[best_i + best_size] == b[best_j + best_size]
    {
        best_size += 1;
    }

    (best_i, best_j, best_size)
}

fn count_matching_chars(a: &[char], b: &[char], b2j: &HashMap<char, Vec<usize>>) -> usize {
    let mut queue = vec![(0usize, a.len(), 0usize, b.len())];
    let mut total = 0usize;

    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = find_longest_match(a, b, b2j, alo, ahi, blo, bhi);
        if k > 0 {
            total += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_matches_python_difflib() {
        let r = sequence_ratio("Gun_AssaultRifle", "Gun_AssaultRifleV2");
        assert_eq!((r * 10000.0).round() / 10000.0, 0.9412);
        assert_eq!(sequence_ratio("", ""), 1.0);
        assert_eq!(sequence_ratio("abc", "xyz"), 0.0);
    }

    #[test]
    fn close_matches_orders_by_similarity() {
        let cands = ["FlammabilityFactor", "MarketValue", "Flammability"];
        let got = get_close_matches("Flammabilty", &cands, 3, 0.7);
        assert_eq!(got, vec!["Flammability", "FlammabilityFactor"]);
    }
}
