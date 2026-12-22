//! El contrato de Mattermost visto desde fuera del crate. Quien consume no puede
//! conceder ni fabricar una `Selection` (`MemoryMattermost::grant` es `pub(crate)`),
//! así que los casos que ni siquiera compilan están como doctests `compile_fail` en
//! el módulo `omabotd::mattermost`, y los que usan selecciones concedidas, en sus
//! pruebas unitarias. Aquí queda lo que un consumidor sí puede tocar.

use omabotd::mattermost::{
    Cursor, MattermostError, MemoryMattermost, Permissions, PostDraft, PostRef,
};

#[test]
fn permissions_are_read_only_values() {
    assert!(Permissions::READ.read() && !Permissions::READ.post());
    assert!(!Permissions::POST.read() && Permissions::POST.post());
    assert_eq!(Permissions::new(true, true), Permissions::READ_POST);
    assert_eq!(Permissions::default(), Permissions::NONE);
}

#[test]
fn public_debug_output_is_redacted() {
    let draft = PostDraft {
        client_key: "CENTINELA-clave".into(),
        channel: "CENTINELA-canal".into(),
        message: "CENTINELA-texto".into(),
        reply_to: None,
    };
    let reference = PostRef::from_raw("CENTINELA-id-remoto");
    let cursor = Cursor::from_raw("CENTINELA-cursor");
    let error = MattermostError::ChannelUnavailable;
    for output in [
        format!("{draft:?}"),
        format!("{reference:?}"),
        format!("{cursor:?}"),
        format!("{error:?}"),
    ] {
        assert!(!output.contains("CENTINELA"), "{output}");
    }
    // Sin concesión, el doble no tiene nada que enseñar.
    assert_eq!(MemoryMattermost::new().post_count(), 0);
}
