use mimir_desktop::recall::{RecallCommand, RecallState};
use mimir_protocol::{CollectionKind, CreateCollectionRequest, CreateItemRequest, Visibility};
use mimir_testkit::LiveServer;

use crate::common::{start_recall, wait_for};

fn shows(ids: &[&str]) -> impl FnMut(&RecallState) -> bool {
    let mut expected: Vec<String> = ids.iter().map(ToString::to_string).collect();
    expected.sort_unstable();
    move |state| {
        let mut shown: Vec<_> = state.items.iter().map(|item| item.id.clone()).collect();
        shown.sort_unstable();
        !state.searching && state.results_collection == state.active_collection && shown == expected
    }
}

#[tokio::test]
async fn collections_filter_results_until_they_are_removed() {
    let server = LiveServer::start().await;
    let create = async |name: &str, kind, query: Option<&str>| {
        let request = CreateCollectionRequest {
            name: name.to_string(),
            kind,
            query: query.map(str::to_string),
            visibility: Visibility::Private,
        };
        server.client.create_collection(&request).await.unwrap().id
    };
    let plain = server.create_text("plain quokka").await;
    let picked = server.create_text("picked").await;
    let tagged = CreateItemRequest {
        raw_text: Some("tagged quokka".into()),
        user_tags: vec!["rust".into()],
        ..CreateItemRequest::default()
    };
    let tagged = server.client.create_item(&tagged).await.unwrap().summary.id;
    let manual = create("Picked", CollectionKind::Manual, None).await;
    let smart = create("Rust", CollectionKind::Smart, Some("tag:rust")).await;
    for id in [&picked, &plain] {
        let added = server.client.add_item_to_collection(&manual, id).await;
        added.unwrap();
    }

    let recall = start_recall(&server.client);
    let all = wait_for(&recall, |state| {
        state.collections.len() == 2 && state.items.len() == 3
    })
    .await;
    assert_eq!(all.active_collection, None);

    let order: Vec<_> = all
        .collections
        .iter()
        .map(|entry| entry.id.clone())
        .collect();
    let items_of = |id: &String| {
        if *id == manual {
            vec![picked.as_str(), plain.as_str()]
        } else {
            vec![tagged.as_str()]
        }
    };
    for id in &order {
        recall.send(RecallCommand::NextCollection);
        let filtered = wait_for(&recall, shows(&items_of(id))).await;
        assert_eq!(filtered.active_collection.as_ref(), Some(id));
    }
    recall.send(RecallCommand::NextCollection);
    wait_for(&recall, shows(&[&plain, &picked, &tagged])).await;
    recall.send(RecallCommand::PreviousCollection);
    wait_for(&recall, shows(&items_of(&order[1]))).await;

    recall.send(RecallCommand::SetCollection(Some(manual.clone())));
    recall.send(RecallCommand::SetQuery("quokka".into()));
    wait_for(&recall, shows(&[&plain])).await;
    recall.send(RecallCommand::SetQuery(String::new()));
    wait_for(&recall, shows(&[&picked, &plain])).await;

    server.client.delete_collection(&manual).await.unwrap();
    recall.send(RecallCommand::Refresh);
    let reset = wait_for(&recall, shows(&[&plain, &picked, &tagged])).await;
    assert_eq!(reset.active_collection, None);
    assert_eq!(reset.collections.len(), 1);
    assert_eq!(reset.collections[0].id, smart);
}
