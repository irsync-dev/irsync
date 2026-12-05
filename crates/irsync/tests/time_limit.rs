//! The shared time limit: 30 s for each step, not for the whole test, and
//! a report that names the step under way when it hits.

mod common;

use std::time::Duration;

use common::limit::{doing, step};
use common::within30;

#[tokio::test(start_paused = true)]
async fn each_step_gets_the_full_limit() {
    within30(async {
        for i in 0..4 {
            step(
                format!("sync {i}"),
                tokio::time::sleep(Duration::from_secs(25)),
            )
            .await;
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
#[should_panic(
    expected = "step 2 (pull from m) has run for 30.0 s and is waiting for the daemon; 1 steps finished before it"
)]
async fn a_step_over_the_limit_is_named_in_the_panic() {
    within30(async {
        step(
            "push to m".into(),
            tokio::time::sleep(Duration::from_secs(5)),
        )
        .await;
        step("pull from m".into(), async {
            doing("waiting for the daemon");
            tokio::time::sleep(Duration::from_secs(60)).await;
        })
        .await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "test timed out: 30 s without a step under way, after 0 steps")]
async fn a_test_without_steps_gets_30_s_in_all() {
    within30(tokio::time::sleep(Duration::from_secs(31))).await;
}
