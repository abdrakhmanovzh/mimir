use mimir_cli::error::MimirError;
use mimir_cli::profile::ProfileStore;
use mimir_protocol::CreateItemRequest;
use mimir_testkit::{GardenVault, TRUE_DESCRIPTION, tags_of};
use serde_json::{Value, json};

use crate::ai::connected_since;
use crate::common::{idle_devices, launch};

#[test]
fn garden_run_applies_the_proposal_live_and_reclassifies_matching_items() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let vault = runtime.block_on(GardenVault::new());
    let profiles = ProfileStore::load(Some(vault.dir.path().join("desktop.toml")), None).unwrap();
    let launched = launch(&vault.dir.path().join("ipc.sock"), profiles, idle_devices());
    let recall = launched.recall;

    runtime.block_on(async {
        let first = connected_since(&recall, 0).await;
        let missing = recall.garden_propose().await;
        assert!(
            matches!(missing, Err(MimirError::GardenerUnavailable)),
            "{missing:?}"
        );
        vault.enable_classifier().await;
        vault.enable_gardener().await;
        assert_eq!(recall.state().session, first);

        let request = CreateItemRequest {
            raw_text: Some("sourdough starter".into()),
            ..CreateItemRequest::default()
        };
        let created = vault.client.create_item(&request).await.unwrap();
        let item = created.summary.id;
        let proposed = vault.run("garden run", "").await.unwrap();
        for expected in [
            "1 item (1 untagged) with thinker",
            "#baking",
            "Kitchen",
            "--apply",
        ] {
            assert!(proposed.contains(expected), "{proposed}");
        }
        let json: Value =
            serde_json::from_str(&vault.run("garden run --json", "").await.unwrap()).unwrap();
        assert_eq!(
            (
                json["proposal"]["new_tags"][0]["name"].clone(),
                json["applied"].clone()
            ),
            (json!("baking"), Value::Null)
        );
        assert_eq!(vault.prompts.lock().unwrap()[0]["tags"], json!(["rust"]));
        assert_eq!(vault.live_taxonomy().await.tags, ["rust"]);
        assert_eq!(vault.client.list_collections().await.unwrap(), []);

        let applied = vault
            .run("garden run --apply --reprocess", "")
            .await
            .unwrap();
        assert!(
            applied.ends_with("Applied: 1 tag updated, 1 collection created, 1 item queued"),
            "{applied}"
        );
        let taxonomy = vault.live_taxonomy().await;
        assert_eq!(taxonomy.tags, ["rust", "baking"]);
        assert_eq!(
            taxonomy.tag_descriptions["baking"].true_description,
            TRUE_DESCRIPTION
        );
        assert_eq!(vault.saved_taxonomy().tags, taxonomy.tags);
        tags_of(&vault.client, &item, &["baking"]).await;
        assert_eq!(recall.state().session, first);

        let names = vec![" kitchen".to_string(), "Garage".to_string()];
        assert_eq!(recall.garden_apply_collections(names).await.unwrap(), 1);
        let ids = vec![item, "deleted".to_string()];
        assert_eq!(recall.reprocess_items(ids).await.unwrap(), 1);
        let proposal = recall.garden_propose().await.unwrap();
        assert!(proposal.is_empty(), "{proposal:?}");
    });
    launched.services.join();
}
