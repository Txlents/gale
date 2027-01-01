//! Decides which client-only mods stay off the server.
//!
//! A mod is client-only when its categories say so and don't also say that
//! it runs on a server. Those mods are skipped, unless the game lists them as
//! needed on the server, the user chose to deploy them, or a deployed mod
//! depends on them.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::{
    game::DedicatedServer,
    profile::{ModKey, export::R2Mod},
    thunderstore::{BorrowedMod, Thunderstore},
};

/// Whether to deploy each client-only mod the user made a choice for.
pub(crate) type ClientModChoices = BTreeMap<ModKey, bool>;

/// A client-only mod in the publication, as the preview lists it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientOnlyMod {
    pub name: String,
    pub deploy: bool,
    /// The deployed mod that depends on this one, when that is the only
    /// reason it is deployed.
    pub required_by: Option<String>,
}

/// Finds the listing of a published mod. Its exact version may have been
/// removed since, in which case the latest one stands in for it.
pub(crate) fn find_listing<'a>(
    thunderstore: &'a Thunderstore,
    r2mod: &R2Mod,
) -> Option<BorrowedMod<'a>> {
    let key = r2mod.key();
    let package = [r2mod.source, r2mod.source.other()]
        .into_iter()
        .find_map(|backend| thunderstore.find_package_by_key(&key, backend))?;
    let ident = r2mod.version_ident();
    let version = package
        .get_version_with_num(ident.version())
        .unwrap_or_else(|| package.latest());
    Some((package, version).into())
}

/// Lists the client-only mods among `mods`, the enabled published mods with
/// their listings. Mods without a listing always count as needed.
pub(crate) fn review(
    mods: &[(&R2Mod, Option<BorrowedMod>)],
    server: &DedicatedServer,
    choices: &ClientModChoices,
) -> Vec<ClientOnlyMod> {
    let mut skipped = HashMap::new();
    let mut client_only = Vec::new();
    let mut deployed = Vec::new();

    for (r2mod, listing) in mods {
        let key = r2mod.key();
        if !listing.is_some_and(|listing| is_client_only(listing, server)) {
            deployed.push((r2mod.ident.as_str(), *listing));
            continue;
        }

        let deploy = choices.get(&key).copied().unwrap_or_else(|| {
            server
                .server_mods
                .iter()
                .any(|name| ModKey::new(name) == key)
        });
        if deploy {
            deployed.push((r2mod.ident.as_str(), *listing));
        } else {
            skipped.insert(key, (client_only.len(), *listing));
        }
        client_only.push(ClientOnlyMod {
            name: r2mod.ident.as_str().to_owned(),
            deploy,
            required_by: None,
        });
    }

    while let Some((name, listing)) = deployed.pop() {
        for (dependency, _) in listing.iter().flat_map(BorrowedMod::dependencies) {
            let Some((index, listing)) = skipped.remove(&ModKey::new(dependency.full_name()))
            else {
                continue;
            };
            client_only[index].deploy = true;
            client_only[index].required_by = Some(name.to_owned());
            deployed.push((dependency.full_name(), listing));
        }
    }

    client_only
}

fn is_client_only(listing: BorrowedMod, server: &DedicatedServer) -> bool {
    let tagged = |categories: &[&str]| {
        listing
            .package
            .categories
            .iter()
            .any(|category| categories.contains(&category.as_str()))
    };
    tagged(&server.client_only_categories) && !tagged(&server.server_categories)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::{game, thunderstore::PackageListing};

    fn listing(name: &str, categories: &[&str], dependencies: &[&str]) -> PackageListing {
        serde_json::from_value(json!({
            "full_name": name,
            "categories": categories,
            "date_created": "2024-01-01T00:00:00Z",
            "date_updated": "2024-01-01T00:00:00Z",
            "has_nsfw_content": false,
            "is_deprecated": false,
            "is_pinned": false,
            "package_url": "https://thunderstore.io/",
            "rating_score": 0,
            "uuid4": Uuid::new_v4(),
            "versions": [{
                "full_name": format!("{name}-1.0.0"),
                "date_created": "2024-01-01T00:00:00Z",
                "dependencies": dependencies,
                "description": "",
                "downloads": 0,
                "file_size": 0,
                "is_active": true,
                "uuid4": Uuid::new_v4(),
                "website_url": ""
            }]
        }))
        .unwrap()
    }

    fn published(name: &str) -> R2Mod {
        serde_json::from_value(json!({
            "name": name,
            "version": { "major": 1, "minor": 0, "patch": 0 },
            "enabled": true
        }))
        .unwrap()
    }

    /// Reviews `listings` with Valheim's rules, as `(name, deploy, required_by)`.
    fn review_valheim(
        listings: &[PackageListing],
        choices: &[(&str, bool)],
    ) -> Vec<(String, bool, Option<String>)> {
        let mods: Vec<_> = listings
            .iter()
            .map(|listing| published(listing.full_name()))
            .collect();
        let mods: Vec<_> = mods
            .iter()
            .zip(listings)
            .map(|(r2mod, listing)| (r2mod, Some(BorrowedMod::latest(listing))))
            .collect();
        let choices = choices
            .iter()
            .map(|(name, deploy)| (ModKey::new(name), *deploy))
            .collect();
        let server = game::from_slug("valheim")
            .and_then(|game| game.dedicated_server.as_ref())
            .unwrap();

        review(&mods, server, &choices)
            .into_iter()
            .map(|entry| (entry.name, entry.deploy, entry.required_by))
            .collect()
    }

    fn skipped(name: &str) -> (String, bool, Option<String>) {
        (name.to_owned(), false, None)
    }

    fn deployed(name: &str) -> (String, bool, Option<String>) {
        (name.to_owned(), true, None)
    }

    fn needed(name: &str, by: &str) -> (String, bool, Option<String>) {
        (name.to_owned(), true, Some(by.to_owned()))
    }

    #[test]
    fn only_mods_tagged_for_clients_alone_are_skipped() {
        let listings = [
            listing("A-Hud", &["Client-side", "Mods"], &[]),
            listing("A-Both", &["Client-side", "Server-side"], &[]),
            // the tags on Hexium
            listing("B-Hud", &["Client-only", "Visuals"], &[]),
            listing("B-Both", &["Client (& Server)"], &[]),
            listing("A-Untagged", &["Mods"], &[]),
            listing("Advize-PlantEasily", &["Client-side"], &[]),
        ];
        assert_eq!(
            review_valheim(&listings, &[]),
            [
                skipped("A-Hud"),
                skipped("B-Hud"),
                deployed("Advize-PlantEasily")
            ]
        );
    }

    #[test]
    fn a_choice_overrides_the_default_in_both_directions() {
        let listings = [
            listing("A-Hud", &["Client-side"], &[]),
            listing("Advize-PlantEasily", &["Client-side"], &[]),
        ];
        assert_eq!(
            review_valheim(&listings, &[("a-hud", true), ("advize-planteasily", false)]),
            [deployed("A-Hud"), skipped("Advize-PlantEasily")]
        );
    }

    #[test]
    fn mods_that_deployed_mods_depend_on_are_never_skipped() {
        let listings = [
            listing("A-Base", &["Client-side"], &[]),
            listing("A-Lib", &["Client-side"], &["a-base-1.0.0"]),
            listing("A-Content", &["Mods"], &["A-Lib-1.0.0"]),
            // nothing deployed needs these
            listing("A-HudLib", &["Client-side"], &[]),
            listing("A-Hud", &["Client-side"], &["A-HudLib-1.0.0"]),
        ];
        assert_eq!(
            review_valheim(&listings, &[("A-Base", false)]),
            [
                needed("A-Base", "A-Lib"),
                needed("A-Lib", "A-Content"),
                skipped("A-HudLib"),
                skipped("A-Hud"),
            ]
        );
    }

    #[test]
    fn a_mod_without_a_listing_is_not_listed_as_client_only() {
        let server = game::from_slug("valheim")
            .and_then(|game| game.dedicated_server.as_ref())
            .unwrap();
        let unknown = published("A-Delisted");
        assert_eq!(
            review(&[(&unknown, None)], server, &ClientModChoices::new()),
            []
        );
    }
}
