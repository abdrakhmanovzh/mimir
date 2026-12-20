use axum::http::{Method, StatusCode};
use mimir_protocol::{FacetCount, ItemSummary, Page, VaultFacets};
use serde_json::json;

use crate::common::{TestApp, classify_plugin, id_of, multi_user_auth};

fn counts(pairs: &[(&str, u64)]) -> Vec<FacetCount> {
    pairs
        .iter()
        .map(|(name, count)| FacetCount {
            name: (*name).to_string(),
            count: *count,
        })
        .collect()
}

async fn facets(user: &TestApp) -> VaultFacets {
    let response = user.get("/v1/facets").await;
    assert_eq!(response.status, StatusCode::OK);
    response.json()
}

async fn search_count(user: &TestApp, filter: &str, name: &str) -> u64 {
    let query = format!("{filter}:{name}").replace(':', "%3A");
    let page: Page<ItemSummary> = user
        .get(&format!("/v1/items?limit=200&q={query}"))
        .await
        .json();
    page.items.len() as u64
}

async fn assert_matches_search(user: &TestApp, facets: &VaultFacets) {
    let groups = [
        ("category", &facets.categories),
        ("tag", &facets.tags),
        ("kind", &facets.kinds),
    ];
    for (filter, group) in groups {
        for facet in group {
            assert_eq!(
                search_count(user, filter, &facet.name).await,
                facet.count,
                "{filter}:{}",
                facet.name
            );
        }
    }
    let active: Page<ItemSummary> = user.get("/v1/items?limit=200").await.json();
    let trashed: Page<ItemSummary> = user.get("/v1/items?limit=200&deleted=true").await.json();
    assert_eq!(
        (active.items.len() as u64, trashed.items.len() as u64),
        (facets.total, facets.trash)
    );
}

#[tokio::test]
async fn facets_count_live_vault_scoped_to_owner_and_consistent_with_search() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(classify_plugin())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");

    assert_eq!(facets(&alice).await, VaultFacets::default());
    assert_eq!(app.get("/v1/facets").await.status, StatusCode::UNAUTHORIZED);

    alice.create_text("alpha", &["Classified", "rust"]).await;
    let beta = id_of(&alice.create_text("beta", &["rust"]).await);
    let gamma = id_of(&alice.create_text("gamma", &["zeta", "aardvark"]).await);
    bob.create_text("delta", &["rust", "bobonly"]).await;
    app.run_jobs().await;

    let classified = facets(&alice).await;
    assert_eq!(
        classified,
        VaultFacets {
            total: 3,
            trash: 0,
            categories: counts(&[("research", 3)]),
            tags: counts(&[("classified", 3), ("rust", 2), ("aardvark", 1), ("zeta", 1)]),
            kinds: counts(&[("article", 3)]),
        }
    );
    assert_matches_search(&alice, &classified).await;

    let response = alice
        .patch(
            &format!("/v1/items/{gamma}"),
            json!({ "user_category": " Animals " }),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK);
    let overridden = facets(&alice).await;
    assert_eq!(
        overridden.categories,
        counts(&[("research", 2), ("animals", 1)])
    );
    assert_matches_search(&alice, &overridden).await;

    alice.delete(&format!("/v1/items/{beta}")).await;
    let trashed = facets(&alice).await;
    assert_eq!(
        trashed,
        VaultFacets {
            total: 2,
            trash: 1,
            categories: counts(&[("animals", 1), ("research", 1)]),
            tags: counts(&[("classified", 2), ("aardvark", 1), ("rust", 1), ("zeta", 1)]),
            kinds: counts(&[("article", 2)]),
        }
    );
    assert_matches_search(&alice, &trashed).await;

    let restored = alice
        .request(Method::POST, &format!("/v1/items/{beta}/restore"), None)
        .await;
    assert_eq!(restored.status, StatusCode::OK);
    assert_eq!(facets(&alice).await, overridden);

    let bobs = facets(&bob).await;
    assert_eq!(
        bobs,
        VaultFacets {
            total: 1,
            trash: 0,
            categories: counts(&[("research", 1)]),
            tags: counts(&[("bobonly", 1), ("classified", 1), ("rust", 1)]),
            kinds: counts(&[("article", 1)]),
        }
    );
    assert_matches_search(&bob, &bobs).await;
}
