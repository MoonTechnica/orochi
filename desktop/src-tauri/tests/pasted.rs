use orochi_desktop::pasted::{address, picture};

#[test]
fn a_pasted_picture_is_fetched_over_https_and_never_from_this_machine() {
    assert!(address("https://example.com/a.png?x=1").is_ok());
    for refused in [
        "http://example.com/a.png",
        "file:///etc/passwd",
        "https://localhost/a.png",
        "https://dev.localhost:8443/a.png",
        "data:image/png;base64,AAAA",
        "not an address",
    ] {
        assert!(address(refused).is_err(), "{refused}");
    }
}

#[tokio::test]
async fn an_address_that_may_not_be_fetched_is_refused_before_anything_is_asked() {
    assert!(picture("http://127.0.0.1:9/a.png").await.is_err());
}
