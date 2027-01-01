//! Scrollback search: match ranges over grid cells (pure, testable).

/// Inclusive column range on one absolute grid line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: i32,
    pub start_col: usize,
    pub end_col: usize,
}

pub fn lowercase_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(|c| c.to_lowercase()).collect()
}

/// Cells of a line as (character, starting column, column width).
/// Matches are case-insensitive and non-overlapping, left to right.
pub fn find_line_matches(
    line: i32,
    cells: &[(char, usize, usize)],
    query: &[char],
) -> Vec<SearchMatch> {
    let mut matches = Vec::new();
    if query.is_empty() || cells.len() < query.len() {
        return matches;
    }

    let mut index = 0;
    while index + query.len() <= cells.len() {
        let hit = cells[index..index + query.len()]
            .iter()
            .zip(query.iter())
            .all(|((c, _, _), expected)| lower_char(*c) == *expected);
        if !hit {
            index += 1;
            continue;
        }
        let start_col = cells[index].1;
        let last = cells[index + query.len() - 1];
        let end_col = last.1 + last.2.saturating_sub(1);
        matches.push(SearchMatch {
            line,
            start_col,
            end_col,
        });
        index += query.len();
    }
    matches
}

fn lower_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(text: &str) -> Vec<(char, usize, usize)> {
        text.chars().enumerate().map(|(i, c)| (c, i, 1)).collect()
    }

    #[test]
    fn finds_case_insensitive_matches() {
        let line = cells("Hello World hello");
        let query = lowercase_chars("HELLO");
        let matches = find_line_matches(7, &line, &query);
        assert_eq!(
            matches,
            vec![
                SearchMatch {
                    line: 7,
                    start_col: 0,
                    end_col: 4
                },
                SearchMatch {
                    line: 7,
                    start_col: 12,
                    end_col: 16
                }
            ]
        );
    }

    #[test]
    fn matches_are_non_overlapping() {
        let line = cells("aaaa");
        let matches = find_line_matches(0, &line, &lowercase_chars("aa"));
        let starts: Vec<usize> = matches.iter().map(|m| m.start_col).collect();
        assert_eq!(starts, vec![0, 2]);
    }

    #[test]
    fn respects_wide_cell_columns() {
        // "a你b": a at col 0 (w1), 你 at col 1 (w2), b at col 3 (w1)
        let line = vec![('a', 0, 1), ('你', 1, 2), ('b', 3, 1)];
        let matches = find_line_matches(-3, &line, &lowercase_chars("你b"));
        assert_eq!(
            matches,
            vec![SearchMatch {
                line: -3,
                start_col: 1,
                end_col: 3
            }]
        );
    }

    #[test]
    fn matches_greek_case() {
        let line = cells("ΣΕΡΑΦΕΙΜ");
        let matches = find_line_matches(1, &line, &lowercase_chars("σεραφ"));
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].start_col, 0);
        assert_eq!(matches[0].end_col, 4);
    }

    #[test]
    fn empty_query_finds_nothing() {
        assert!(find_line_matches(0, &cells("abc"), &[]).is_empty());
    }
}
