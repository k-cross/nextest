// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Listing the tests in one Buck2 test target.
//!
//! What this prints becomes the set of tests Buck2 knows about, so anything
//! left out here is never run.

use crate::{
    errors::Result,
    output::{BuckTestStatus, ListedTest, display_name, write_json_line},
    pipeline::Context,
};
use nextest_session::{
    FilterBound, MismatchReason, NextestRunMode, RunIgnored, TestFilter, UnfilteredTestCase,
};

/// Lists the target's tests as the JSON Buck2's `parse_test_listing` reads.
pub(crate) fn list(cx: &Context) -> Result<()> {
    let config = cx.load_config()?;
    let profile = cx.load_profile(&config)?;
    let ctx = cx.session_context();
    let filter = TestFilter::default_set(NextestRunMode::Test, RunIgnored::All);
    let session = cx.build_session(&ctx, &profile, &filter, FilterBound::DefaultSet)?;

    let listed = session
        .test_list()
        .iter_tests()
        .filter(|test| test.test_info.filter_match.is_match())
        .map(|test| {
            let kind = test.test_info.kind.clone();
            let ignored = test.test_info.ignored;
            let filter = UnfilteredTestCase {
                name: test.name.clone(),
                kind: kind.expect("the kind of every test in a listed binary is known"),
                ignored,
            };
            Ok(ListedTest {
                name: display_name(&cx.label, test.name),
                filter: serde_json::to_string(&filter)?,
                status: ignored.then_some(BuckTestStatus::Skip),
                message: ignored.then(|| MismatchReason::Ignored.to_string()),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    write_json_line(&listed)
}
