use std::any::Any;

use futures::future;
use stremio_derive::Model;
use url::Url;

use crate::{
    models::{
        ctx::Ctx,
        streaming_server::{is_server_addon_url, PlaybackDevice, ServerAddons, StreamingServer},
    },
    runtime::{
        msg::{Action, ActionCtx, ActionStreamingServer},
        EnvError, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        addon::{Descriptor, Manifest},
        profile::Profile,
        streaming_server::{
            DeviceInfo, DownloadInfo, NetworkInfo, Settings as StreamingServerSettings,
            SettingsResponse,
        },
    },
    unit_tests::{addon_fixture, default_fetch_handler, Request, TestEnv, FETCH_HANDLER},
};

const STREAMING_SERVER_URL: &str = "http://127.0.0.1:11470";
const SERVER_ADDON_URL: &str = "http://127.0.0.1:11470/myplaylist/manifest.json";
const SERVER_ADDON_ID: &str = "org.stremio.myplaylist";

#[derive(Model, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    streaming_server: StreamingServer,
}

fn server_addon_manifest() -> Manifest {
    Manifest {
        id: SERVER_ADDON_ID.to_owned(),
        name: "MyPlaylist".to_owned(),
        ..addon_fixture(SERVER_ADDON_URL).manifest
    }
}

fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    match request {
        Request { url, method, .. } if method == "GET" && url == "http://127.0.0.1:11470/settings" => {
            future::ok(Box::new(SettingsResponse {
                base_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
                values: StreamingServerSettings {
                    app_path: String::new(),
                    cache_root: String::new(),
                    server_version: String::new(),
                    cache_size: None,
                    bt_max_connections: 0,
                    bt_handshake_timeout: 0,
                    bt_request_timeout: 0,
                    bt_download_speed_soft_limit: 0.0,
                    bt_download_speed_hard_limit: 0.0,
                    bt_min_peers_for_stable: 0,
                    proxy_streams_enabled: false,
                    remote_https: None,
                    transcode_profile: None,
                },
                options: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url == SERVER_ADDON_URL => {
            future::ok(Box::new(server_addon_manifest()) as Box<dyn Any + Send>).boxed_env()
        }
        Request { url, .. } if url == "http://127.0.0.1:11470/casting" => {
            future::ok(Box::<Vec<PlaybackDevice>>::default() as Box<dyn Any + Send>).boxed_env()
        }
        Request { url, .. } if url == "http://127.0.0.1:11470/network-info" => {
            future::ok(Box::new(NetworkInfo {
                available_interfaces: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url == "http://127.0.0.1:11470/device-info" => {
            future::ok(Box::new(DeviceInfo {
                available_hardware_accelerations: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url.starts_with("http://127.0.0.1:11470/downloader") => {
            future::ok(Box::<Vec<DownloadInfo>>::default() as Box<dyn Any + Send>).boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

fn reload_with_addons(addons: Vec<Descriptor>) -> Vec<Descriptor> {
    reload_with(fetch_handler, addons)
}

fn reload_with(
    handler: impl Fn(Request) -> TryEnvFuture<Box<dyn Any + Send>> + Send + Sync + 'static,
    addons: Vec<Descriptor>,
) -> Vec<Descriptor> {
    *FETCH_HANDLER.write().unwrap() = Box::new(handler);
    let profile = Profile {
        addons,
        ..Default::default()
    };
    let (streaming_server, ..) = StreamingServer::new::<TestEnv>(&profile);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
            streaming_server,
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::StreamingServer(ActionStreamingServer::Reload),
        })
    });
    let addons = runtime.model().unwrap().ctx.profile.addons.to_owned();
    addons
}

#[test]
fn server_addon_is_installed_when_the_server_loads() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let addons = reload_with_addons(vec![]);
    assert_eq!(
        addons
            .iter()
            .map(|addon| (addon.manifest.id.as_str(), addon.transport_url.as_str()))
            .collect::<Vec<_>>(),
        vec![(SERVER_ADDON_ID, SERVER_ADDON_URL)],
        "the server's add-on is installed"
    );
}

#[test]
fn server_addon_from_a_previous_server_is_replaced() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let other = addon_fixture("https://other_addon");
    let previous_server = Descriptor {
        manifest: Manifest {
            id: SERVER_ADDON_ID.to_owned(),
            ..addon_fixture("http://192.168.0.10:11470/myplaylist/manifest.json").manifest
        },
        ..addon_fixture("http://192.168.0.10:11470/myplaylist/manifest.json")
    };
    let addons = reload_with_addons(vec![other.to_owned(), previous_server]);
    assert_eq!(
        addons
            .iter()
            .map(|addon| addon.transport_url.as_str())
            .collect::<Vec<_>>(),
        vec!["https://other_addon/", SERVER_ADDON_URL],
        "other add-ons stay and the previous server's add-on is replaced"
    );
}

#[test]
fn server_addon_changes_in_place_when_the_server_offers_something_else() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let other = addon_fixture("https://other_addon");
    let before = Descriptor {
        manifest: Manifest {
            description: Some("before".to_owned()),
            ..server_addon_manifest()
        },
        ..addon_fixture(SERVER_ADDON_URL)
    };
    let addons = reload_with_addons(vec![before, other]);
    assert_eq!(
        addons
            .iter()
            .map(|addon| addon.transport_url.as_str())
            .collect::<Vec<_>>(),
        vec![SERVER_ADDON_URL, "https://other_addon/"],
        "no add-on leaves or moves"
    );
    assert_eq!(addons[0].manifest, server_addon_manifest());
}

#[test]
fn server_addon_is_given_to_the_next_account() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let profile = Profile::default();
    let (streaming_server, ..) = StreamingServer::new::<TestEnv>(&profile);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
            streaming_server,
        },
        vec![],
        1000,
    );
    let has_server_addon = || {
        let model = runtime.model().unwrap();
        let addons = &model.ctx.profile.addons;
        addons
            .iter()
            .filter(|addon| addon.transport_url.as_str() == SERVER_ADDON_URL)
            .count()
    };
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::StreamingServer(ActionStreamingServer::Reload),
        })
    });
    assert_eq!(has_server_addon(), 1, "installed when the server loads");
    // What a login, a logout and a profile switch do: the add-ons of the account replace all.
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UninstallAddon(Descriptor {
                manifest: server_addon_manifest(),
                ..addon_fixture(SERVER_ADDON_URL)
            })),
        })
    });
    assert_eq!(has_server_addon(), 1, "given back when it is missing");
}

#[test]
fn switching_profile_keeps_the_add_ons_of_the_profile() {
    use crate::{
        types::{
            api::{APIResult, AuthenticateProfileResponse, CollectionResponse, SuccessResponse},
            profile::{Auth, AuthKey, User},
            True,
        },
    };
    use chrono::Utc;
    use std::sync::{Arc, Mutex};

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let account = Arc::new(Mutex::new(vec![addon_fixture("https://other_addon")]));
    let saved = account.clone();
    *FETCH_HANDLER.write().unwrap() = Box::new(move |request: Request| {
        if request.url.ends_with("/premiumPrefs/authenticateProfile") {
            return future::ok(Box::new(APIResult::Ok(AuthenticateProfileResponse {
                auth_key: AuthKey("profile_key".to_owned()),
                user: User {
                    id: "profile".into(),
                    ..Default::default()
                },
            })) as Box<dyn Any + Send>)
            .boxed_env();
        }
        if request.url == "https://api.strem.io/api/addonCollectionGet" {
            let addons = if request.body.contains("master_key") {
                vec![addon_fixture("https://torrentio_addon")]
            } else {
                saved.lock().unwrap().to_owned()
            };
            return future::ok(Box::new(APIResult::Ok(CollectionResponse {
                addons,
                last_modified: Utc::now(),
            })) as Box<dyn Any + Send>)
            .boxed_env();
        }
        if request.url == "https://api.strem.io/api/addonCollectionSet" {
            let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            assert_eq!(body["authKey"], "profile_key", "the main account is not written");
            *saved.lock().unwrap() = serde_json::from_value(body["addons"].to_owned()).unwrap();
            return future::ok(Box::new(APIResult::Ok(SuccessResponse { success: True {} }))
                as Box<dyn Any + Send>)
            .boxed_env();
        }
        if request.url.starts_with("https://api.strem.io/") {
            return future::err(EnvError::Fetch("not part of this test".to_owned())).boxed_env();
        }
        // The same answers as the server of these tests, at an address other devices can use.
        fetch_handler(Request {
            url: request.url.replace("192.168.0.20", "127.0.0.1"),
            ..request
        })
    });
    let mut profile = Profile {
        auth: Some(Auth {
            key: AuthKey("master_key".to_owned()),
            user: User {
                id: "master".into(),
                ..Default::default()
            },
        }),
        addons: vec![
            addon_fixture("https://torrentio_addon"),
            Descriptor {
                manifest: server_addon_manifest(),
                ..addon_fixture("http://192.168.0.20:11470/myplaylist/manifest.json")
            },
        ],
        ..Default::default()
    };
    profile.settings.streaming_server_url = Url::parse("http://192.168.0.20:11470").unwrap();
    let (streaming_server, ..) = StreamingServer::new::<TestEnv>(&profile);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
            streaming_server,
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::StreamingServer(ActionStreamingServer::Reload),
        })
    });
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::SwitchProfile {
                profile_id: Some("profile".into()),
                pin: None,
            }),
        })
    });
    let urls = |addons: &[Descriptor]| {
        addons
            .iter()
            .map(|addon| addon.transport_url.to_string())
            .collect::<Vec<_>>()
    };
    let expected = vec![
        "https://torrentio_addon/".to_owned(),
        "https://other_addon/".to_owned(),
        "http://192.168.0.20:11470/myplaylist/manifest.json".to_owned(),
    ];
    assert_eq!(urls(&account.lock().unwrap()), expected, "in the account");
    assert_eq!(
        urls(&runtime.model().unwrap().ctx.profile.addons),
        expected,
        "on this device"
    );
}

#[test]
fn a_new_add_on_of_the_server_is_installed_from_its_list() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let new_addon = format!("{STREAMING_SERVER_URL}/server-addons/radio/manifest.json");
    let handler = {
        let new_addon = new_addon.to_owned();
        move |request: Request| {
            if request.url == format!("{STREAMING_SERVER_URL}/server-addons.json") {
                future::ok(Box::new(ServerAddons {
                    paths: [
                        "myplaylist/manifest.json",
                        "server-addons/radio/manifest.json",
                        "https://elsewhere.example/server-addons/x/manifest.json",
                        "settings",
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                }) as Box<dyn Any + Send>)
                .boxed_env()
            } else if request.url == new_addon {
                future::ok(Box::new(Manifest {
                    id: "org.example.radio".to_owned(),
                    ..addon_fixture(&new_addon).manifest
                }) as Box<dyn Any + Send>)
                .boxed_env()
            } else {
                fetch_handler(request)
            }
        }
    };
    let addons = reload_with(handler, vec![]);
    assert_eq!(
        addons
            .iter()
            .map(|addon| addon.transport_url.as_str())
            .collect::<Vec<_>>(),
        vec![SERVER_ADDON_URL, new_addon.as_str()],
        "the ones in the list, and nothing that is not an add-on of this server"
    );
}

#[test]
fn the_add_ons_of_a_server_are_known_by_their_place() {
    let is = |url: &str| is_server_addon_url(&Url::parse(url).unwrap());
    assert!(is(SERVER_ADDON_URL));
    assert!(is("https://a.example:12470/iptv/manifest.json"));
    assert!(is("https://a.example:12470/server-addons/radio/manifest.json"));
    assert!(!is("https://a.example/radio/manifest.json"));
    assert!(!is("https://a.example/myiptv/manifest.json"));
    assert!(!is("https://a.example/server-addons/manifest.json"));
}
