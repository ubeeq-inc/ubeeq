use serde_json::{Value, json};
use ubeeq_collection_release::{
    destination_key,
    observations::{Destination, Destinations},
};

fn choices() -> Destinations<'static> {
    Destinations::new("tenant", "creator", "collection").unwrap()
}
fn gallery() -> (Value, Value, Value) {
    (
        json!({"tenantId":"tenant","creatorId":"creator","collectionId":"collection","authority":"native",
       "enabled":true,"accountId":"connection","remoteGalleryId":"folder-uuid"}),
        json!({"tenantId":"tenant","externalAccountId":"connection","platform":"deviantart",
       "externalUserId":"account","externalUsername":"Artist-1","token":"never-copy"}),
        json!({"externalAccountId":"connection","externalCollectionExternalId":"folder-uuid",
       "publicUrl":"https://deviantart.com/artist-1/gallery/777/paintings?private=never-copy"}),
    )
}

#[test]
fn native_and_existing_bindings_use_only_the_five_identity_fields() {
    let native = choices().native("local").unwrap();
    assert_eq!(
        native.key(),
        r#"["local","creator","native:creator","collection","collection"]"#
    );
    let mut original = native.binding().clone();
    original["token"] = json!("private");
    original["additional"] = json!({"identity":"other"});
    assert_eq!(Destination::from_binding(&original).unwrap(), native);
    for name in [
        "provider",
        "accountId",
        "connectionId",
        "targetId",
        "postType",
    ] {
        for value in [
            json!(""),
            json!("\n"),
            json!(" bad"),
            json!("a\u{7f}b"),
            json!(false),
            Value::Null,
        ] {
            let mut row = original.clone();
            row[name] = value;
            assert!(Destination::from_binding(&row).is_err());
        }
    }
    assert!(Destinations::new("", "creator", "collection").is_err());
    assert!(choices().native("bad ").is_err());
    let long = "x".repeat(1_000);
    assert!(
        Destinations::new("t", &long, "c")
            .unwrap()
            .native("local")
            .is_err()
    );
}

#[test]
fn website_targets_remain_bound_to_the_selected_workspace_and_site() {
    let target = json!({"tenantId":"tenant","id":"target","workspaceId":"owner","websiteId":"site","accountId":"host"});
    let bind = |v: &Value| choices().website("owner", "site", "pictures", v);
    assert_eq!(
        bind(&target).unwrap().key(),
        r#"["website","host","target","target","gallery:pictures"]"#
    );
    for k in ["tenantId", "workspaceId", "websiteId"] {
        let mut v = target.clone();
        v[k] = json!("other");
        assert!(bind(&v).is_err());
    }
    let mut bound = target.clone();
    bound["connectionId"] = json!("account-link");
    assert_eq!(
        bind(&bound).unwrap().binding()["connectionId"],
        "account-link"
    );
    bound["connectionId"] = json!("");
    assert!(bind(&bound).is_err());
    assert!(choices().website("owner", "site", "", &target).is_err());
}

#[test]
fn forums_only_use_a_creator_owned_selected_channel() {
    let mut record = json!({"tenantId":"tenant","creatorIdentityId":"creator","communityDestinationId":"selected",
        "provider":"discord","channelType":15,"remoteChannelId":"channel","communityInstallationId":"install"});
    let bind = |v: &Value| choices().forum("selected", v);
    assert_eq!(
        bind(&record).unwrap().key(),
        r#"["discord","install","install","channel","forum"]"#
    );
    record["remoteGuildId"] = json!("group");
    record["discordBotConnectionId"] = json!("bot");
    assert_eq!(
        bind(&record).unwrap().key(),
        r#"["discord","group","bot","channel","forum"]"#
    );
    for k in [
        "creatorIdentityId",
        "tenantId",
        "communityDestinationId",
        "channelType",
        "provider",
    ] {
        let mut v = record.clone();
        v[k] = json!("other");
        assert!(bind(&v).is_err());
    }
}

#[test]
fn galleries_use_public_numbers_only_and_strip_private_parts() {
    let (mut mapping, mut account, mut album) = gallery();
    let bind = |m: &Value, a: &Value, g: &Value| {
        choices()
            .gallery(m, "deviantart", Some(a), Some(g))
            .unwrap()
    };
    let candidate = bind(&mapping, &account, &album);
    assert_eq!(
        candidate.key(),
        r#"["deviantart","account","connection","folder-uuid","gallery"]"#
    );
    assert_eq!(
        candidate.key(),
        destination_key(candidate.binding()).unwrap()
    );
    assert_eq!(
        candidate.gallery_url(),
        Some("https://www.deviantart.com/Artist-1/gallery/777")
    );
    assert!(!format!("{candidate:?}").contains("never-copy"));
    for raw in [
        "https://artist-1:private@deviantart.com/artist-1/gallery/12",
        "https://deviantart.com/other/gallery/12",
        "https://user.invalid/artist-1/gallery/12",
        "https://deviantart.com/artist-1/gallery/folder-uuid",
    ] {
        album["publicUrl"] = json!(raw);
        assert!(bind(&mapping, &account, &album).gallery_url().is_none());
    }
    mapping["remoteGalleryId"] = json!("9");
    album["externalCollectionExternalId"] = json!("9");
    album["publicUrl"] = json!("https://deviantart.com/artist-1/gallery/11");
    assert_eq!(
        bind(&mapping, &account, &album).gallery_url(),
        Some("https://www.deviantart.com/Artist-1/gallery/9")
    );
    account["platform"] = json!("custom");
    let third_party = choices()
        .gallery(&mapping, "custom", Some(&account), Some(&album))
        .unwrap();
    assert!(third_party.gallery_url().is_none());
    let missing = choices().gallery(&mapping, "custom", None, None).unwrap();
    assert_eq!(missing.binding()["accountId"], "connection");
    assert!(missing.gallery_url().is_none());
}

#[test]
fn reject_unrelated_mappings_accounts_and_galleries() {
    let (mapping, account, album) = gallery();
    for (i, fields) in [
        &[
            "tenantId",
            "creatorId",
            "collectionId",
            "authority",
            "enabled",
            "accountId",
            "remoteGalleryId",
        ][..],
        &["tenantId", "externalAccountId", "platform"],
        &[
            "tenantId",
            "externalAccountId",
            "externalCollectionExternalId",
            "platform",
        ],
    ]
    .into_iter()
    .enumerate()
    {
        for field in fields {
            let mut triple = [mapping.clone(), account.clone(), album.clone()];
            triple[i][*field] = json!("foreign");
            assert!(
                choices()
                    .gallery(&triple[0], "deviantart", Some(&triple[1]), Some(&triple[2]))
                    .is_err(),
                "{i} {field}"
            );
        }
    }
}
