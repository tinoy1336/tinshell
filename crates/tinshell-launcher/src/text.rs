//! Tiered fuzzy matcher shared by app search, emoji search and unit names.

const TIER_EXACT: f64 = 4000.0;
const TIER_PREFIX: f64 = 3000.0;
const TIER_WORD: f64 = 2200.0;
const TIER_INSIDE: f64 = 1200.0;
const TIER_FUZZY: f64 = 500.0;

fn fuzzy_subsequence(q: &[char], t: &[char]) -> Option<(f64, usize, usize)> {
    let mut score = 0.0;
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut run_len = 0usize;
    let mut best_run = 0usize;
    let mut first_match: Option<usize> = None;
    for (ti, ch) in t.iter().enumerate() {
        if qi >= q.len() {
            break;
        }
        if *ch == q[qi] {
            if first_match.is_none() {
                first_match = Some(ti);
            }
            if qi == 0 && ti == 0 {
                score += 100.0;
            }
            if ti > 0 && matches!(t[ti - 1], ' ' | '-' | '_' | '.') {
                score += 15.0;
            }
            if prev_match.is_some_and(|prev| ti == prev + 1) {
                run_len += 1;
                score += 10.0 + run_len as f64 * 4.0;
            } else {
                run_len = 1;
                score += 5.0;
            }
            if run_len > best_run {
                best_run = run_len;
            }
            score += (8.0 - ti as f64).max(0.0);
            prev_match = Some(ti);
            qi += 1;
        }
    }
    (qi == q.len()).then(|| (score, first_match.unwrap_or(0), best_run))
}

/// Score `text` against `query`, case-insensitive. Zero means no match.
pub fn fuzzy_score(query: &str, text: &str) -> f64 {
    if query.is_empty() {
        return 0.0;
    }
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    if q.is_empty() || !t.contains(&q[0]) {
        return 0.0;
    }
    let length_penalty = ((t.len() as f64 - q.len() as f64).max(0.0) * 2.0).min(200.0);
    if t == q {
        return TIER_EXACT;
    }
    let lower_t: String = t.iter().collect();
    let lower_q: String = q.iter().collect();
    if let Some(byte_index) = lower_t.find(&lower_q) {
        let index = lower_t[..byte_index].chars().count();
        if index == 0 {
            return TIER_PREFIX - length_penalty;
        }
        let previous = t[index - 1];
        if matches!(previous, ' ' | '-' | '_' | '.' | ':' | '/' | '(') {
            return TIER_WORD - length_penalty - (index as f64).min(100.0);
        }
        return TIER_INSIDE - length_penalty - (index as f64).min(100.0);
    }

    let Some((mut score, first, best_run)) = fuzzy_subsequence(&q, &t) else {
        return 0.0;
    };
    if first > 0 && !matches!(t[first - 1], ' ' | '-' | '_' | '.' | ':' | '/') {
        return 0.0;
    }
    if q.len() >= 3 && best_run * 2 <= q.len() {
        return 0.0;
    }
    score -= (t.len().saturating_sub(q.len())) as f64 * 0.5;
    TIER_FUZZY.min(score.round().max(1.0))
}

/// Filter and rank items by a score, descending. Non-matches drop.
pub fn rank<T, F>(items: &[T], mut score_of: F) -> Vec<(usize, f64)>
where
    F: FnMut(&T) -> f64,
{
    let mut out: Vec<(usize, f64)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let score = score_of(item);
            (score > 0.0).then_some((index, score))
        })
        .collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_order_exact_prefix_word_and_subsequence() {
        assert_eq!(fuzzy_score("cat", "cat"), TIER_EXACT);
        assert!(fuzzy_score("cat", "cathedral") > fuzzy_score("cat", "copy cat"));
        assert!(fuzzy_score("cat", "copy cat") > fuzzy_score("cat", "scatter"));
        assert!(fuzzy_score("cat", "scatter") > 0.0);
        assert_eq!(fuzzy_score("book", "bottle with popping cork"), 0.0);
        assert_eq!(fuzzy_score("", "anything"), 0.0);
        assert_eq!(fuzzy_score("zzz", "cat"), 0.0);
    }

    #[test]
    fn rank_drops_non_matches_and_sorts_descending() {
        let items = ["cat", "catalog", "concatenate"];
        let ranked = rank(&items, |item| fuzzy_score("cat", item));
        assert_eq!(ranked.len(), 3);
        assert_eq!(items[ranked[0].0], "cat");
        assert!(ranked.windows(2).all(|pair| pair[0].1 >= pair[1].1));
    }
}
