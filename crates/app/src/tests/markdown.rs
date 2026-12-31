// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use crate::model::markdown::{ImageCache, load_images, parse};

#[tokio::test]
async fn image_aliases_share_one_budget_and_cached_bytes_count() {
    let root = tempfile::tempdir().unwrap();
    for name in ["a.png", "b.png"] {
        std::fs::write(root.path().join(name), [1, 2, 3]).unwrap();
    }
    let client = crate::workspace::replace(None, Some(root.path().into()))
        .await
        .unwrap()
        .unwrap()
        .client;
    let blocks = parse("![](a.png?v=1) ![](./a.png#v) ![](b.png)");
    let cache = load_images("x.md", &blocks, ImageCache::new(), client.clone(), 6).await;
    assert_eq!(cache.len(), 2);
    assert!(cache.values().all(Option::is_some));
    let limited = load_images("x.md", &blocks, cache, client.clone(), 5).await;
    assert!(limited["a.png"].is_some());
    assert!(limited["b.png"].is_none());
    let retry = load_images("x.md", &parse("![](b.png)"), limited, client.clone(), 5).await;
    assert!(retry["b.png"].is_some());
    client.shutdown().await.unwrap();
}
