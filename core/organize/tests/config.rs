use lazymail_organize::Config;

#[test]
fn an_edit_made_on_a_device_that_had_not_seen_the_other_is_kept() {
    // The laptop was offline when the doctor was protected; the desktop never saw that and
    // later changed the folders and the protected list itself.
    let mut laptop = Config::default();
    laptop.protect("mydoctor.com", 100);
    laptop.changed = 100;

    let mut desktop = Config::default();
    desktop.remove_folder("Travel").unwrap();
    desktop.unprotect("chase.com", 200);
    desktop.changed = 200;

    for merged in [laptop.merge(&desktop), desktop.merge(&laptop)] {
        assert_eq!(merged.protected_add, ["mydoctor.com"]);
        assert_eq!(merged.protected_remove, ["chase.com"]);
        assert!(!merged.has("Travel"));
        assert_eq!(merged.changed, 200);
    }
}

#[test]
fn of_two_decisions_about_one_entry_the_later_wins_and_a_tie_protects() {
    let mut a = Config::default();
    a.protect("shop.example", 100);
    a.changed = 100;
    let mut b = Config::default();
    b.unprotect("shop.example", 200);
    b.changed = 200;
    for merged in [a.merge(&b), b.merge(&a)] {
        assert!(merged.protected_add.is_empty());
        assert_eq!(merged.protected_remove, ["shop.example"]);
    }

    b.protected_at.insert("shop.example".into(), 100);
    for merged in [a.merge(&b), b.merge(&a)] {
        assert_eq!(merged.protected_add, ["shop.example"]);
        assert!(merged.protected_remove.is_empty());
    }
}

#[test]
fn merging_a_copy_with_itself_changes_nothing() {
    let mut a = Config::default();
    a.protect("one.example", 5);
    a.unprotect("two.example", 6);
    a.changed = 6;
    assert_eq!(a.merge(&a), a);
}

#[test]
fn two_devices_with_the_same_entries_in_another_order_settle() {
    let mut laptop = Config::default();
    laptop.protect("x.example", 100);
    laptop.changed = 100;
    let mut desktop = Config::default();
    desktop.protect("y.example", 100);
    desktop.changed = 100;

    let synced = laptop.merge(&desktop);
    let again = desktop.merge(&synced);
    assert_eq!(again, synced);
    assert_eq!(laptop.merge(&again), synced);
}

#[test]
fn copies_changed_in_the_same_second_settle_on_one_folder_set() {
    let mut laptop = Config::default();
    laptop.add_folder("Pets").unwrap();
    laptop.changed = 300;
    let mut desktop = Config::default();
    desktop.add_folder("Hobbies").unwrap();
    desktop.changed = 300;

    let on_laptop = laptop.merge(&desktop);
    let on_desktop = desktop.merge(&laptop);
    assert_eq!(on_laptop, on_desktop);
    assert_eq!(on_laptop.merge(&desktop), on_laptop);
    assert_eq!(desktop.merge(&on_laptop), on_laptop);
}
