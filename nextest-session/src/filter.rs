// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Parsing filtersets against a profile's known groups.

use itertools::Itertools;
use nextest_filtering::{
    Filterset, FiltersetKind, KnownGroups, ParseContext, errors::FiltersetParseErrors,
};

/// Parses a set of filterset inputs, reporting every bad one at once rather
/// than stopping at the first.
///
/// `known_groups` comes from the profile: `group()` is legal in a filterset,
/// so the set of valid group names must be known before one is compiled.
pub fn parse_filtersets(
    pcx: &ParseContext<'_>,
    inputs: &[impl AsRef<str>],
    kind: FiltersetKind,
    known_groups: &KnownGroups,
) -> Result<Vec<Filterset>, Vec<FiltersetParseErrors>> {
    let (filtersets, all_errors): (Vec<_>, Vec<_>) = inputs
        .iter()
        .map(|input| Filterset::parse(input.as_ref().to_owned(), pcx, kind, known_groups))
        .partition_result();

    if all_errors.is_empty() {
        Ok(filtersets)
    } else {
        Err(all_errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_invalid_filterset_is_reported() {
        let pcx = ParseContext::without_graph();
        let parse = |inputs: &[&str]| {
            parse_filtersets(&pcx, inputs, FiltersetKind::Test, &KnownGroups::Unavailable)
        };

        let filtersets = parse(&["all()", "test(foo)"]).expect("both filtersets are valid");
        assert_eq!(filtersets.len(), 2);

        let errors = parse(&["test(", "all()", "nonsense_predicate(foo)"])
            .expect_err("two of the filtersets are invalid");
        let inputs: Vec<_> = errors.iter().map(|error| error.input.as_str()).collect();
        assert_eq!(inputs, ["test(", "nonsense_predicate(foo)"]);
    }
}
