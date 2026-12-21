use omabotd::asana::{Access, AsanaAuthorizer, AsanaReader, MemoryAsana, Project};

fn db(name: &str, private_id: &str) -> MemoryAsana {
    MemoryAsana::new([(private_id.into(), Project { name: name.into() })], [])
}

#[test]
fn grants_and_references_are_bound_to_selection_and_account() {
    let first = db("Trabajo", "asana-private-project-a");
    let second = db("Trabajo", "asana-private-project-b");
    let a = first.select(&["Trabajo"]).unwrap();
    let a_grant = first.grant_read(&a, true).unwrap();
    let b = second.select(&["Trabajo"]).unwrap();
    let b_grant = second.grant_read(&b, true).unwrap();

    assert_eq!(
        second.projects(&a, &a_grant),
        Err(omabotd::asana::Error::WrongAccountOrSelection)
    );
    let project = first.projects(&a, &a_grant).unwrap()[0].0;
    assert_eq!(
        second.tasks(project, &b, &b_grant),
        Err(omabotd::asana::Error::NotSelected)
    );
    assert!(first.grant_read(&a, false).is_none());
    let _ = Access::Read;
    let rendered = format!(
        "{a:?} {a_grant:?} {:?}",
        first.projects(&a, &a_grant).unwrap()
    );
    assert!(!rendered.contains("asana-private-project"));
}

#[test]
fn granted_selection_does_not_authorize_another_selection() {
    let store = db("Trabajo", "asana-private-project");
    let selected = store.select(&["Trabajo"]).unwrap();
    let other = store.select(&[]).unwrap();
    let grant = store.grant_read(&selected, true).unwrap();
    assert_eq!(
        store.projects(&other, &grant),
        Err(omabotd::asana::Error::WrongAccountOrSelection)
    );
}

#[test]
fn duplicate_project_names_are_rejected_without_widening_reads() {
    let store = MemoryAsana::new(
        [
            (
                "private-a".into(),
                Project {
                    name: "Trabajo".into(),
                },
            ),
            (
                "private-b".into(),
                Project {
                    name: "Trabajo".into(),
                },
            ),
        ],
        [],
    );

    assert_eq!(
        store.select(&["Trabajo"]),
        Err(omabotd::asana::Error::AmbiguousSelection)
    );

    // Nombres únicos siguen seleccionando exclusivamente el proyecto indicado.
    let unique = MemoryAsana::new(
        [
            (
                "private-a".into(),
                Project {
                    name: "Trabajo".into(),
                },
            ),
            (
                "private-b".into(),
                Project {
                    name: "Personal".into(),
                },
            ),
        ],
        [],
    );
    let selection = unique.select(&["Trabajo"]).unwrap();
    let grant = unique.grant_read(&selection, true).unwrap();
    let projects = unique.projects(&selection, &grant).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].1.name, "Trabajo");
}
