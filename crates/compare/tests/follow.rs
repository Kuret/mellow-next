//! When to load the leading pane's address in another pane.
use mellow_compare::{Course, Follow, Visit};

const SITE: &str = "https://news.test/";

fn group() -> Follow {
    let mut follow = Follow::new(3, 0);
    for pane in 0..3 {
        follow.address(0, pane, SITE, true, false);
    }
    assert!(follow.tick(10_000).is_empty());
    follow
}

fn visits(follow: &mut Follow, until: u64) -> Vec<Visit> {
    (0..=until)
        .step_by(100)
        .flat_map(|now| follow.tick(now))
        .collect()
}

#[test]
fn only_a_pane_that_did_not_get_there_is_sent() {
    let mut follow = group();
    let next = "https://news.test/story?id=4";
    follow.address(100, 0, next, true, false);
    follow.address(400, 1, next, true, false);
    assert_eq!(follow.course(1), Course::Same);
    assert_eq!(follow.course(2), Course::Underway);
    assert_eq!(
        visits(&mut follow, 20_000),
        [Visit {
            pane: 2,
            url: next.into()
        }]
    );
    follow.address(3000, 2, next, true, false);
    assert_eq!(follow.course(2), Course::Same);
    assert_eq!(follow.place(0), follow.place(2));
}

#[test]
fn a_form_result_is_never_repeated() {
    let mut follow = group();
    follow.address(100, 0, "https://news.test/order", false, false);
    assert!(visits(&mut follow, 20_000).is_empty());
    assert_eq!(follow.course(1), Course::Elsewhere);
    assert_eq!(follow.joining(), None);
    // The next ordinary page brings everyone back.
    follow.address(21_000, 0, "https://news.test/thanks", true, false);
    assert_eq!(visits(&mut follow, 24_000).len(), 2);
}

#[test]
fn a_pane_that_is_redirected_is_sent_once_and_can_still_rejoin() {
    let mut follow = group();
    follow.address(100, 0, "https://news.test/account", true, false);
    assert_eq!(visits(&mut follow, 2000).len(), 2);
    for pane in 1..3 {
        follow.address(2100, pane, "https://login.test/", true, false);
    }
    assert!(visits(&mut follow, 60_000).is_empty());
    assert_eq!(follow.course(1), Course::Elsewhere);
    assert_ne!(follow.origin(0), follow.origin(1));
    follow.address(61_000, 1, "https://news.test/account", true, false);
    assert_eq!(follow.course(1), Course::Same);
}

#[test]
fn a_slow_load_gets_time_to_finish() {
    let mut follow = group();
    let next = "https://news.test/story";
    follow.loading(2, true);
    follow.address(0, 0, next, true, false);
    follow.address(0, 1, next, true, false);
    assert!(visits(&mut follow, 5000).is_empty());
    follow.address(5100, 2, next, true, false);
    follow.loading(2, false);
    assert!(visits(&mut follow, 20_000).is_empty());
}

#[test]
fn decorations_and_anchors_are_the_same_page_but_a_route_is_not() {
    let mut follow = group();
    follow.address(
        0,
        1,
        "https://news.test/?utm_source=x&fbclid=9",
        true,
        false,
    );
    follow.address(0, 2, "https://news.test/#top", true, true);
    assert_eq!(follow.course(1), Course::Same);
    assert_eq!(follow.course(2), Course::Same);
    follow.address(0, 2, "https://news.test/#/inbox", true, true);
    assert_eq!(follow.course(2), Course::Elsewhere);
}

#[test]
fn a_page_that_rewrites_its_address_while_scrolling_is_left_alone() {
    let mut follow = group();
    let route = "https://news.test/story-2";
    follow.address(100, 0, route, true, true);
    assert!(visits(&mut follow, 20_000).is_empty());
    // The same change right after a click is a step to another page.
    let mut follow = group();
    follow.acted(50);
    follow.address(100, 0, route, true, true);
    assert_eq!(visits(&mut follow, 5000).len(), 2);
}

#[test]
fn choosing_another_leader_moves_nobody() {
    let mut follow = group();
    follow.address(100, 1, "https://news.test/consent", true, false);
    follow.lead(1);
    assert!(visits(&mut follow, 20_000).is_empty());
    assert_eq!(follow.course(0), Course::Elsewhere);
    // Its next page is where the others already are.
    follow.address(21_000, 1, SITE, true, false);
    assert!(visits(&mut follow, 30_000).is_empty());
    assert_eq!(follow.course(0), Course::Same);
}

#[test]
fn two_addresses_that_only_differ_in_their_query_are_left_alone() {
    let mut follow = group();
    follow.address(0, 0, "https://news.test/orders?id=1", true, false);
    follow.address(0, 1, "https://news.test/orders?id=2", true, false);
    follow.address(0, 2, "https://news.test/orders?id=1", true, false);
    assert!(visits(&mut follow, 20_000).is_empty());
    assert_eq!(follow.course(1), Course::Elsewhere);
    assert_ne!(follow.place(0), follow.place(1));
}

#[test]
fn an_address_that_works_once_is_never_loaded_in_another_pane() {
    for url in [
        "https://app.test/callback?code=LEADER&state=a#access_token=T",
        "https://app.test/home?ticket=ST-1",
        "https://app.test/home#id_token=T",
        "https://app.test/home#/?session_id=4",
        "https://app.test/oauth/done",
        "https://app.test/reset-password",
        "https://app.test/logout",
        "https://app.test/orders/4/delete",
        "https://app.test/home;jsessionid=A1B2C3",
        "https://app.test/shop;jsessionid=A1B2C3/cart",
        "https://app.test/home?PHPSESSID=4f",
        "https://app.test/home?oobCode=x",
        "https://app.test/home?invite_code=x",
        "https://app.test/accept/Zx81kd",
        "https://app.test/join/a1b2",
        "https://app.test/login/7c9e6679f1",
        "https://app.test/t/9kQ2",
        "https://app.test/users/sign_out",
        "https://app.test/Sign-Out",
        "https://app.test/#/reset/abc",
        "https://app.test/#!/join/a1b2",
        "https://app.test/app#/x/eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
        "https://app.test/docs/3fa85f64-5717-4562-b3fc-2c963f66afa6",
        "https://app.test/x/8f14e45fceea167a5a36dedd4bea2543",
        "https://app.test/email/confirmation/x7Kq2",
        "https://app.test/verification/x7Kq2",
        "https://app.test/l/x7Kq2mm",
        "https://app.test/accept/abcdef",
        "https://app.test/one-click-unsubscribe?u=5",
        "https://app.test/?action=logout",
        "https://app.test/index.php?a=1&do=log_out",
        "https://app.test/item/7?add-to-cart=7",
        "https://app.test/cart/add/7",
        "https://app.test/list?delete=4",
    ] {
        let mut follow = group();
        follow.address(100, 0, url, true, false);
        assert!(visits(&mut follow, 20_000).is_empty(), "{url}");
        assert_eq!(follow.joining(), None, "{url}");
        assert_eq!(follow.course(1), Course::Elsewhere, "{url}");
    }
}

#[test]
fn only_a_route_survives_behind_the_hash() {
    for (url, sent) in [
        (
            "https://app.test/a?q=cats#results",
            "https://app.test/a?q=cats",
        ),
        ("https://app.test/a#/inbox/4", "https://app.test/a#/inbox/4"),
        (
            "https://app.test/news/how-to-cancel-a-subscription",
            "https://app.test/news/how-to-cancel-a-subscription",
        ),
        (
            "https://app.test/artikel/6381234/aansprakelijkheidsverzekering-wordt-duurder.html",
            "https://app.test/artikel/6381234/aansprakelijkheidsverzekering-wordt-duurder.html",
        ),
        (
            "https://app.test/find?postcode=1234AB&q=key",
            "https://app.test/find?postcode=1234AB&q=key",
        ),
        ("https://app.test/login", "https://app.test/login"),
        (
            "https://app.test/news/accept-no-less?action=view",
            "https://app.test/news/accept-no-less?action=view",
        ),
        (
            "https://app.test/cart?mode=list",
            "https://app.test/cart?mode=list",
        ),
        (
            "https://app.test/2026/12/31/x",
            "https://app.test/2026/12/31/x",
        ),
    ] {
        let mut follow = group();
        follow.address(100, 0, url, true, false);
        let found = visits(&mut follow, 20_000);
        assert_eq!(found.len(), 2, "{url}");
        assert!(found.iter().all(|visit| visit.url == sent), "{found:?}");
    }
}

#[test]
fn every_new_document_counts_even_at_the_same_address() {
    let mut follow = group();
    let before = follow.document(1);
    follow.address(100, 1, "https://news.test/#top", true, true);
    assert_eq!(follow.document(1), before);
    follow.address(200, 1, SITE, true, false);
    follow.address(300, 1, SITE, true, false);
    assert_eq!(follow.document(1), before + 2);
}

#[test]
fn an_anchor_added_by_the_click_itself_is_not_another_page() {
    let mut follow = group();
    let before = (follow.place(0), follow.place(1));
    // The leading page reacts before the other pane got its click. That
    // click still has to go through.
    follow.address(100, 0, "https://news.test/#ship1", true, true);
    assert_eq!((follow.place(0), follow.place(1)), before);
    follow.address(200, 0, "https://news.test/ship", true, true);
    assert_ne!(follow.place(0), before.0);
    assert_eq!(follow.place(1), before.1);
}
