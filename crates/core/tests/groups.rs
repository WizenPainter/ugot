use ugot_core::{groups::*, *};

fn store(n: usize) -> (Store, Vec<i64>) {
    let s = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let ids = (0..n).map(|i| s.save_account(NewAccount { email: format!("{}@x.dev", (b'a' + i as u8) as char), name: "".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e.clone(), "u") }).unwrap().id).collect();
    (s, ids)
}
/// "Work(a Clients(b)) c": what the sidebar shows.
fn shape(s: &Store) -> String {
    let (g, a) = (s.groups().unwrap(), s.accounts().unwrap());
    let (mut out, mut open) = (String::new(), 0);
    for l in tree(&g, &a) {
        while open > l.depth { out.push(')'); open -= 1 }
        if !out.is_empty() && !out.ends_with('(') { out.push(' ') }
        match l.item {
            Item::Account(id) => out.push_str(&a.iter().find(|a| a.id == id).unwrap().email[..1]),
            Item::Group(id) => { out.push_str(&g.iter().find(|g| g.id == id).unwrap().name); out.push('('); open += 1 }
        }
    }
    out + &")".repeat(open)
}

#[test]
fn moves_reorders_and_undoes() {
    let (s, a) = store(4);
    assert_eq!(shape(&s), "a b c d");
    let work = s.add_group(" Work ", None).unwrap();
    let clients = s.add_group("Clients", Some(work)).unwrap();
    s.move_item(Item::Account(a[1]), Spot::Into(Some(clients))).unwrap();
    s.move_item(Item::Account(a[0]), Spot::Before(Item::Group(clients))).unwrap();
    assert_eq!(shape(&s), "Work(a Clients(b)) c d");
    let before = s.arrangement().unwrap();
    s.move_item(Item::Account(a[3]), Spot::Before(Item::Group(work))).unwrap();
    s.move_item(Item::Account(a[2]), Spot::After(Item::Account(a[0]))).unwrap();
    assert_eq!(shape(&s), "d Work(a c Clients(b))");
    s.move_item(Item::Group(clients), Spot::Into(None)).unwrap();
    s.move_item(Item::Account(a[0]), Spot::After(Item::Account(a[0]))).unwrap();
    assert_eq!(shape(&s), "d Work(a c) Clients(b)");
    s.arrange(&before).unwrap();
    assert_eq!((shape(&s), s.arrangement().unwrap()), ("Work(a Clients(b)) c d".into(), before.clone()));
    s.dissolve_group(work).unwrap();
    s.dissolve_group(clients).unwrap();
    s.add_group("Other", None).unwrap();
    assert_eq!(shape(&s), "a b c d Other()");
    s.arrange(&before).unwrap();
    assert_eq!(shape(&s), "Work(a Clients(b)) c d");
}
#[test]
fn never_in_circles_nor_too_deep() {
    let (s, _) = store(1);
    let one = s.add_group("1", None).unwrap();
    let two = s.add_group("2", Some(one)).unwrap();
    let three = s.add_group("3", Some(two)).unwrap();
    for to in [Spot::Into(Some(one)), Spot::Into(Some(three)), Spot::After(Item::Group(three))] { assert!(s.move_item(Item::Group(one), to).is_err()) }
    s.add_group("4", Some(three)).unwrap();
    let other = s.add_group("Other", None).unwrap();
    assert!(s.move_item(Item::Group(one), Spot::Into(Some(other))).is_err());
    assert_eq!(shape(&s), "1(2(3(4()))) Other() a");
    assert!(s.set_account_place(1, "", "a/b/c/d/e").is_err());
    assert_eq!(s.groups().unwrap().len(), 5, "nothing is left of a path that was refused");
}
#[test]
fn dissolving_keeps_what_was_inside() {
    let (s, a) = store(3);
    s.set_account_place(a[0], "", "Work/Clients").unwrap();
    s.set_account_place(a[1], "", "Work").unwrap();
    s.set_account_place(a[2], "", "Clients").unwrap();
    let work = s.groups().unwrap().iter().find(|g| g.name == "Work").unwrap().id;
    // "Clients" alone is the group already there, not a second one.
    assert_eq!(shape(&s), "Work(Clients(a c) b)");
    s.add_group("Clients", None).unwrap();
    s.dissolve_group(work).unwrap();
    assert_eq!(shape(&s), "Clients 2(a c) b Clients()");
    assert_eq!(s.accounts().unwrap().len(), 3);
}
#[test]
fn names_and_paths() {
    let (s, a) = store(4);
    s.set_account_place(a[0], " Shop ", "work / clients").unwrap();
    s.set_account_place(a[1], "", "WORK").unwrap();
    s.set_account_place(a[2], "", "Home/Clients").unwrap();
    let all = s.accounts().unwrap();
    assert_eq!(all.iter().map(|a| a.group.as_str()).collect::<Vec<_>>(), ["work/clients", "work", "Home/Clients", ""]);
    let called = |n: &str| accounts_called(&all, n);
    assert_eq!((called("Work"), called("Work/Clients"), called("clients"), called("shop"), called("d@x.dev")), (vec![a[0], a[1]], vec![a[0]], vec![a[0], a[2]], vec![a[0]], vec![a[3]]));
    assert!(called("lie").is_empty() && called("").is_empty() && called("/").is_empty());
    let g = s.groups().unwrap();
    let id = |n: &str| g.iter().find(|g| g.name == n).unwrap().id;
    assert!(s.rename_group(id("Home"), "Work").is_err() && s.rename_group(id("Home"), "  ").is_err());
    s.rename_group(id("work"), "Work").unwrap();
    s.rename_group(id("Home"), "In/Out").unwrap();
    assert_eq!(s.account(a[2]).unwrap().unwrap().group, "In-Out/Clients");
    let (one, two) = (s.add_group("New group", None).unwrap(), s.add_group("New group", None).unwrap());
    assert_eq!(path(&s.groups().unwrap(), Some(two)), "New group 2");
    s.collapse_group(one, true).unwrap();
    assert!(s.groups().unwrap().iter().any(|g| g.id == one && g.collapsed));
    s.set_account_place(a[0], "Shop", "").unwrap();
    assert_eq!(s.account(a[0]).unwrap().unwrap().group_id, None);
}
