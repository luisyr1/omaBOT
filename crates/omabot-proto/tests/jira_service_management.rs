//! Regresiones del contrato local de Jira Service Management desde fuera del crate:
//! solo la API pública, como la usaría un consumidor.

use std::collections::BTreeSet;

use omabot_proto::jira_service_management::{
    COMMENT_AUTHOR, CommentVisibility, InMemoryJsm, JsmAuthorizer, JsmCommenter, JsmError,
    JsmGrant, JsmPermission, JsmReader, RequestRef,
};

const PROVIDER_IDS: [&str; 4] = ["HELP-PRIV-7", "HELP-PRIV-8", "PORTAL-1", "PORTAL-2"];

fn fixture() -> InMemoryJsm {
    InMemoryJsm::new()
        .with_service_desk("cuenta-a", "PORTAL-1", "Ayuda")
        .with_service_desk("cuenta-a", "PORTAL-2", "Facturación")
        .with_service_desk("cuenta-b", "PORTAL-1", "Ayuda B")
        .with_request(
            "cuenta-a",
            "PORTAL-1",
            "HELP-PRIV-7",
            "Impresora",
            "No imprime",
            "Abierta",
            "Hardware",
        )
        .unwrap()
        .with_request(
            "cuenta-a",
            "PORTAL-2",
            "HELP-PRIV-8",
            "Factura",
            "Importe raro",
            "Abierta",
            "Cobros",
        )
        .unwrap()
        .with_comment(
            "cuenta-a",
            "HELP-PRIV-7",
            "Cliente",
            "Gracias",
            CommentVisibility::Public,
        )
        .unwrap()
        .with_comment(
            "cuenta-a",
            "HELP-PRIV-7",
            "Agente",
            "Revisar tóner",
            CommentVisibility::Internal,
        )
        .unwrap()
}

fn perms(list: &[JsmPermission]) -> BTreeSet<JsmPermission> {
    list.iter().copied().collect()
}

fn desks(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|d| (*d).to_owned()).collect()
}

fn grant(jsm: &mut impl JsmAuthorizer, selection: &str, list: &[JsmPermission]) -> JsmGrant {
    jsm.authorize("cuenta-a", selection, desks(&["PORTAL-1"]), perms(list))
        .unwrap()
}

/// El consumidor solo recibe el lector: puede leer, no autorizar.
fn consumer_summaries(reader: &dyn JsmReader, grant: &JsmGrant) -> Vec<String> {
    reader
        .list_requests("cuenta-a", grant)
        .unwrap()
        .into_iter()
        .map(|view| view.summary)
        .collect()
}

fn first_ref(jsm: &InMemoryJsm, grant: &JsmGrant) -> RequestRef {
    jsm.list_requests("cuenta-a", grant).unwrap()[0]
        .reference
        .clone()
}

fn comments_of(jsm: &mut InMemoryJsm) -> Vec<(String, CommentVisibility)> {
    let audit = grant(
        jsm,
        "auditoria",
        &[
            JsmPermission::ReadRequests,
            JsmPermission::ReadPublicComments,
            JsmPermission::ReadInternalComments,
        ],
    );
    let reference = first_ref(jsm, &audit);
    let detail = jsm.read_request("cuenta-a", &audit, &reference).unwrap();
    jsm.revoke(&audit).unwrap();
    detail
        .comments
        .into_iter()
        .map(|c| (c.body, c.visibility))
        .collect()
}

#[test]
fn consumidor_lee_solo_el_alcance_autorizado() {
    let mut jsm = fixture();
    let read = grant(&mut jsm, "sel", &[JsmPermission::ReadRequests]);
    assert_eq!(consumer_summaries(&jsm, &read), ["Impresora"]);
}

#[test]
fn permisos_filtran_comentarios_y_bloquean_escrituras() {
    let mut jsm = fixture();
    let public_only = grant(
        &mut jsm,
        "sel",
        &[
            JsmPermission::ReadRequests,
            JsmPermission::ReadPublicComments,
            JsmPermission::AddInternalComment,
        ],
    );
    let reference = first_ref(&jsm, &public_only);
    let detail = jsm
        .read_request("cuenta-a", &public_only, &reference)
        .unwrap();
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].visibility, CommentVisibility::Public);

    let before = comments_of(&mut jsm);
    assert_eq!(
        jsm.add_comment(
            "cuenta-a",
            &public_only,
            &reference,
            "Respuesta",
            CommentVisibility::Public
        ),
        Err(JsmError::PermissionDenied(JsmPermission::AddPublicComment))
    );
    assert_eq!(comments_of(&mut jsm), before);

    let added = jsm
        .add_comment(
            "cuenta-a",
            &public_only,
            &reference,
            "  Nota del bot  ",
            CommentVisibility::Internal,
        )
        .unwrap();
    assert_eq!(added.author, COMMENT_AUTHOR);
    assert_eq!(added.body, "Nota del bot");
    assert_eq!(comments_of(&mut jsm).len(), before.len() + 1);

    let no_read = grant(&mut jsm, "sin-lectura", &[JsmPermission::AddPublicComment]);
    assert_eq!(
        jsm.list_requests("cuenta-a", &no_read),
        Err(JsmError::PermissionDenied(JsmPermission::ReadRequests))
    );
}

#[test]
fn concesion_sustituida_o_revocada_deja_de_valer_con_sus_handles() {
    let mut jsm = fixture();
    let all = [JsmPermission::ReadRequests, JsmPermission::AddPublicComment];
    let first = grant(&mut jsm, "sel", &all);
    let old_ref = first_ref(&jsm, &first);
    let second = grant(&mut jsm, "sel", &all);
    let before = comments_of(&mut jsm);

    assert_eq!(
        jsm.list_requests("cuenta-a", &first),
        Err(JsmError::InvalidGrant)
    );
    assert_eq!(
        jsm.add_comment(
            "cuenta-a",
            &first,
            &old_ref,
            "tarde",
            CommentVisibility::Public
        ),
        Err(JsmError::InvalidGrant)
    );
    // Handle de la concesión anterior con la vigente: no se acepta.
    assert_eq!(
        jsm.add_comment(
            "cuenta-a",
            &second,
            &old_ref,
            "cruzado",
            CommentVisibility::Public
        ),
        Err(JsmError::InvalidReference)
    );
    assert_eq!(comments_of(&mut jsm), before);

    jsm.revoke(&second).unwrap();
    assert_eq!(
        jsm.list_requests("cuenta-a", &second),
        Err(JsmError::InvalidGrant)
    );
    assert_eq!(jsm.revoke(&second), Err(JsmError::InvalidGrant));
}

#[test]
fn handles_de_otra_seleccion_otra_cuenta_u_otra_instancia_se_rechazan() {
    let mut jsm = fixture();
    let read = [JsmPermission::ReadRequests, JsmPermission::AddPublicComment];
    let a = grant(&mut jsm, "a", &read);
    let b = grant(&mut jsm, "b", &read);
    let ref_a = first_ref(&jsm, &a);
    assert_eq!(
        jsm.read_request("cuenta-a", &b, &ref_a),
        Err(JsmError::InvalidReference)
    );
    assert_eq!(
        jsm.list_requests("cuenta-b", &a),
        Err(JsmError::WrongAccount)
    );

    let mut other = fixture();
    let foreign = grant(&mut other, "a", &read);
    let foreign_ref = first_ref(&other, &foreign);
    assert_eq!(
        jsm.list_requests("cuenta-a", &foreign),
        Err(JsmError::WrongInstance)
    );
    assert_eq!(
        jsm.read_request("cuenta-a", &a, &foreign_ref),
        Err(JsmError::WrongInstance)
    );
    assert_eq!(jsm.revoke(&foreign), Err(JsmError::WrongInstance));
    let before = comments_of(&mut jsm);
    assert_eq!(
        jsm.add_comment(
            "cuenta-a",
            &a,
            &foreign_ref,
            "ajeno",
            CommentVisibility::Public
        ),
        Err(JsmError::WrongInstance)
    );
    assert_eq!(
        jsm.add_comment("cuenta-a", &a, &ref_a, "   ", CommentVisibility::Public),
        Err(JsmError::EmptyComment)
    );
    assert_eq!(comments_of(&mut jsm), before);
}

#[test]
fn preparacion_rechaza_portales_y_solicitudes_desconocidos() {
    assert_eq!(
        InMemoryJsm::new()
            .with_request("cuenta-a", "PORTAL-X", "K", "s", "d", "e", "t")
            .err(),
        Some(JsmError::UnknownServiceDesk)
    );
    assert_eq!(
        fixture()
            .with_request("cuenta-a", "PORTAL-1", "HELP-PRIV-7", "s", "d", "e", "t")
            .err(),
        Some(JsmError::DuplicateRequest)
    );
    assert_eq!(
        fixture()
            .with_comment(
                "cuenta-b",
                "HELP-PRIV-7",
                "x",
                "y",
                CommentVisibility::Public
            )
            .err(),
        Some(JsmError::UnknownRequest)
    );
}

#[test]
fn ninguna_salida_publica_expone_ids_del_proveedor() {
    let mut jsm = fixture();
    let g = jsm
        .authorize(
            "cuenta-a",
            "todo",
            desks(&["PORTAL-1", "PORTAL-2"]),
            perms(&[
                JsmPermission::ReadRequests,
                JsmPermission::ReadPublicComments,
                JsmPermission::ReadInternalComments,
                JsmPermission::AddInternalComment,
            ]),
        )
        .unwrap();
    let listed = jsm.list_requests("cuenta-a", &g).unwrap();
    assert_eq!(listed.len(), 2);
    let mut outputs = vec![format!("{listed:?}"), format!("{g:?}"), format!("{jsm:?}")];
    for view in &listed {
        outputs.push(format!(
            "{:?}",
            jsm.read_request("cuenta-a", &g, &view.reference)
        ));
        outputs.push(format!(
            "{:?}",
            jsm.add_comment(
                "cuenta-a",
                &g,
                &view.reference,
                "nota",
                CommentVisibility::Internal
            )
        ));
        outputs.push(format!(
            "{:?}",
            jsm.add_comment(
                "cuenta-a",
                &g,
                &view.reference,
                "nota",
                CommentVisibility::Public
            )
        ));
    }
    for output in outputs {
        for id in PROVIDER_IDS {
            assert!(!output.contains(id), "se filtra {id} en {output}");
        }
    }
}
