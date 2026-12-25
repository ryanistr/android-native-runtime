use application_storage::db::StateDb;
use application_storage::game_storage::{GameStorage, GameStorageError, GameStorageKind};
use std::path::{Path, PathBuf};

#[test]
fn keeps_one_movable_root_per_package() {
    let db = StateDb::open_in_memory().unwrap();
    let games = GameStorage::new(&db);
    let hsr = PathBuf::from("/mnt/mainline/games/android");
    games
        .set(
            "com.HoYoverse.hkrpgoversea",
            &hsr,
            "Honkai Star Rail",
            GameStorageKind::External,
        )
        .unwrap();

    let record = games.get("com.HoYoverse.hkrpgoversea").unwrap().unwrap();
    assert_eq!(record.root, hsr);
    assert_eq!(record.folder, "Honkai Star Rail");
    assert_eq!(record.kind, GameStorageKind::External);
    assert_eq!(
        record.directory(),
        Path::new("/mnt/mainline/games/android/Honkai Star Rail")
    );

    // Moving replaces the mapping instead of adding a second row.
    let moved = PathBuf::from("/mnt/mainline/games/android2");
    games
        .set(
            "com.HoYoverse.hkrpgoversea",
            &moved,
            "HSR",
            GameStorageKind::External,
        )
        .unwrap();
    let all = games.list().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].root, moved);
    assert_eq!(all[0].folder, "HSR");

    assert!(games.remove("com.HoYoverse.hkrpgoversea").unwrap());
    assert!(games.list().unwrap().is_empty());
    assert!(games.get("com.HoYoverse.hkrpgoversea").unwrap().is_none());
    assert!(!games.remove("com.HoYoverse.hkrpgoversea").unwrap());
}

#[test]
fn rejects_unsafe_roots_folders_and_packages() {
    let db = StateDb::open_in_memory().unwrap();
    let games = GameStorage::new(&db);
    for root in ["relative/dir", "/", "/mnt/../etc", ""] {
        assert!(matches!(
            games.set("com.example.game", Path::new(root), "Game", GameStorageKind::External),
            Err(GameStorageError::InvalidRoot { .. })
        ));
    }
    for folder in ["", "..", "a/b", "x\0y"] {
        assert!(matches!(
            games.set(
                "com.example.game",
                Path::new("/mnt/games"),
                folder,
                GameStorageKind::External
            ),
            Err(GameStorageError::InvalidFolder { .. })
        ));
    }
    for package in ["", "bad package", "../evil", "a/b"] {
        assert!(matches!(
            games.set(
                package,
                Path::new("/mnt/games"),
                "Game",
                GameStorageKind::External
            ),
            Err(GameStorageError::InvalidPackage { .. })
        ));
    }
    assert!(games.list().unwrap().is_empty());
}
