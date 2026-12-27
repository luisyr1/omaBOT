//! Claves y notas inventadas. Las que imitan a un proveedor van partidas para no parecer de verdad.

use super::*;

fn levels(text: &str) -> Vec<Level> {
    judge(&text.lines().collect::<Vec<_>>(), &[])
}

fn maybe(level: Level) -> bool {
    matches!(level, Level::Maybe(_))
}

fn joined(parts: &[&str]) -> String {
    parts.concat()
}

#[test]
fn what_is_surely_a_key_stays_out() {
    let mix = "aB3dE5fG7hJ9kL1mN3pQ5rS7";
    let providers: Vec<String> = [
        ("sk-ant-", mix),
        ("sk-proj-", mix),
        ("sk_live_", mix),
        ("rk_test_", mix),
        ("whsec_", mix),
        ("xoxb-", "123456789012-abcDEF123"),
        ("xapp-", "1-A123-456-abcdef"),
        ("ntn_", mix),
        ("secret_", mix),
        ("hf_", mix),
        ("gsk_", mix),
        ("glpat-", mix),
        ("ghp_", mix),
        ("github_pat_", mix),
        ("npm_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3z"),
        ("pypi-", mix),
        ("lin_api_", mix),
        ("tvly-", mix),
        ("shpat_", mix),
        ("AKIA", "IOSFODNN7EXAMPLE"),
        ("AIza", "SyA1234567890abcdefghijklmnopqrstu"),
        ("https://hooks.slack.com/services/", "T000/B000/XXXX"),
        ("https://discord.com/api/webhooks/", "123/abc"),
        ("AGE-SECRET-KEY-1", "QQQQQQQQ"),
    ]
    .iter()
    .map(|(prefix, rest)| format!("Para entrar uso {}", joined(&[prefix, rest])))
    .collect();
    // La tilde se quita al probar: así ningún buscador de claves las toma por verdaderas.
    let spelled = [
        "contraseña: Gato4481",
        "Contraseña del wifi: Gato!Verde",
        "La contraseña del wifi es Gato4481",
        "**Pass~word:** hunter22",
        "- **Wifi pass~word**: Tr0ub4dor",
        "| wifi pass~word | hunter22 |",
        "pass~word=$ecretoLargo99",
        "DB_PASS~WORD=Gato4481",
        "PGPASS~WORD=Gato4481 psql -h casa",
        "pass~wd: abc123def",
        "pass~phrase = Gato4481",
        "api~_key: \"a1~b2~c3~d4~e5~f6~g7\"",
        "{\"user\":\"ana\",\"pass~word\":\"Gato4481\",\"n\":1}",
        "API~ key: a1~b2~c3~d4~e5~f6~g7",
        "access~ key = a1~b2~c3~d4~e5~f6~g7",
        "client~_secret: a1~b2~c3~d4~e5~f6~g7",
        "MI_TO~KEN=a1~b2~c3~d4~e5~f6~g7",
        "Authorization: Bea~rer a1~b2~c3~d4~e5~f6~g7",
        "cu~rl -u ana:Gato4481 https://casa.example",
        "cu~rl --user ana:gatoverde https://casa.example",
        "mysql -u root -pGato4481",
        "sshpass -p gatoverde ssh casa",
        "herramienta --pass~word gatoverde",
        "postgres://ana:gatoverde@casa.example/base",
        "DefaultEndpointsProtocol=https;AccountName=x;Account~Key=Zm~9v~Ym~Fy~YmF6~cXV4~Cg==",
        "Endpoint=sb://x/;SharedAccess~Key=Zm~9v~Ym~Fy~YmF6~cXV4~Cg=",
        "Frase semilla: 1. abandon 2. ability 3. able 4. above 5. absent 6. absorb 7. absurd 8. abuse",
        "pass~word: my-secret-pass~word1",
        "contraseña: <Tortuga>4481",
        "contraseña: Gato...4481",
    ];
    let spelled = spelled.map(|text| text.replace('~', ""));
    for text in providers.iter().chain(&spelled) {
        assert_eq!(levels(text), [Level::Sure], "{text}");
    }
}

#[test]
fn what_could_be_a_key_is_shown_with_a_reason() {
    for text in [
        "contraseña: gatoverde",
        "La contraseña del wifi es gatoverde",
        "contraseña: correct horse battery staple",
        "contraseña Gato1234 para todo",
        "Gato1234 es la contraseña del router",
        "pass: gatoverde",
        "pw gato4481",
        "WIFI_PASS=gatoverde",
        "PIN: 4821",
        "PIN 4821",
        "El pin de la tarjeta es 4821",
        "la clave de la caja es Tomate22",
        "clave wifi = gatoverde",
        "La llave de la nube: a1b2c3d4",
        "El código del portal es 2580",
        "Código de la alarma: 7741#",
        "Visa 4111 1111 1111 1111, caduca en mayo, CVV 123",
        "CVV: 123",
        "2FA de respaldo: 8841-2290",
        "Códigos de recuperación: 1a2b3c4d 5e6f7a8b",
        "abandon ability able about above absent absorb abstract absurd abuse access accident",
        "clave wifi Tortuga4481",
        "wifi casa: Tortuga4481",
        "Router admin admin1234",
        "Netflix: ana@example.com / Tortuga4481",
        "la contraseña de Netflix (la de siempre) Tortuga4481",
        "contraseña del correo la he cambiado a Tortuga4481",
        "ana:Tortuga4481@192.168.1.4",
        "contraseña \"luna llena\"",
        "contraseña «luna llena»",
        "contraseña: \"luna de papel\"",
        "contraseña: 'luna de papel'",
        "contraseña: «luna de papel»",
        "Contraseña: luna de papel",
        "Contraseña = luna de papel",
        "La contraseña es luna de papel",
        "La contraseña del router es luna de papel",
        "La contraseña de la red es luna de papel",
        "contraseña “luna de papel”",
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYzz12zzKEY",
    ] {
        assert!(maybe(levels(text)[0]), "{text}: {:?}", levels(text));
    }
}

#[test]
fn less_known_prefixes_are_shown() {
    for prefix in ["sbp_", "dckr_pat_"] {
        let text = joined(&["usa ", prefix, "a1b2c3d4e5f6g7h8i9j0"]);
        assert!(maybe(levels(&text)[0]), "{prefix}");
    }
}

#[test]
fn examples_only_count_when_they_are_the_whole_value() {
    for text in [
        "Authorization: Bearer $NOTION_KEY",
        "curl -H \"Authorization: Bearer ${NOTION_KEY}\" https://api.example/v1",
        "API_KEY=your_key_here",
        "OPENAI_API_KEY=sk-xxxxxxxxxxxxxxxxxxxxxxxx",
        "OPENAI_API_KEY=sk-...",
        "max_token: 200000",
        "max_tokens = 4096",
        "password: <tu contraseña>",
        "password: \"<tu contraseña>\"",
        "password = os.environ[\"PASSWORD\"]",
        "token = args.token",
        "curl -u $USER_NAME:$USER_KEY https://api.example",
        "docker run -u 1000:1000 casa",
        "Her password manager is 1Password",
        "- **Password:**",
    ] {
        assert_eq!(levels(text), [Level::Clean], "{text}");
    }
}

/// Notas como las que apunta un agente de una persona cualquiera. Ninguna puede desaparecer, y casi
/// todas tienen que entrar sin molestar.
const NOTES: &str = "\
Se llama Ana y vive en Lugo con su pareja.
Prefiere que la tuteen y respuestas cortas.
Su cumpleaños es el 14 de marzo.
Tiene dos hijos, Leo de 7 años y Mara de 4.
La reforma de la cocina empieza el 12 de enero.
El fontanero se llama Paco, 600 123 456.
Alergia a los frutos secos, sobre todo a las nueces.
Le gusta el café solo y el té verde por la tarde.
Trabaja de 8:00 a 15:00 y no quiere avisos después.
El coche es un Seat León de 2019, matrícula 1234 KLM.
La ITV caduca el 03/06/2027.
La caldera hay que revisarla cada año en octubre.
La reunión con el gestor es el martes a las 10:30.
El presupuesto de la obra es de 14.500 euros.
Su talla de camiseta es la M y calza un 38.
Usa Linux en el portátil y Android en el móvil.
Su editor es Neovim y su terminal es Ghostty.
El proyecto principal se llama Faro y está en la fase 2.
Le pone nerviosa que le cambien los planes a última hora.
Quiere aprender alemán este año, nivel A2.
El médico de cabecera es la doctora Souto.
Toma vitamina D los lunes.
Los jueves tiene pádel a las 19:00.
La vecina del 3.º B riega las plantas en agosto.
Mañana llega un paquete de la tienda de cerámica.
No le gustan los emojis en los correos de trabajo.
El vuelo a Berlín es el IB3676 a las 7:45.
La reserva del hotel es para dos noches.
Prefiere la ventanilla y viajar por la mañana.
El perro se llama Kira y le toca vacuna en mayo.
Le interesan la historia medieval y los faros.
La clave es ser constante y no agobiarse.
La clave del éxito está en preguntar antes.
Las claves del proyecto son la sencillez y el plazo.
El punto clave de la reunión fue el calendario.
Perdió las llaves de casa en verano.
Las llaves están en el cajón de la entrada.
La llave inglesa está en el garaje.
Guarda sus contraseñas en 1Password.
Nunca le pidas la contraseña de nada.
Cambia las contraseñas cada seis meses.
Usa contraseñas de al menos 12 caracteres.
Olvida a menudo la contraseña del banco.
La contraseña del wifi está en la nevera.
Le regalaron un pin de su grupo favorito.
Colecciona pins de ciudades.
Pin the weekly tab and read it on Mondays.
El código postal es 27001.
El código del curso está en el campus virtual.
Le gusta el código limpio y con pruebas.
El código QR de la entrada está en el correo.
El secreto de la tortilla es la cebolla.
Es muy buena guardando secretos.
El token de la lavandería cuesta dos euros.
Quiere gastar menos tokens en los resúmenes.
La sesión caduca cada 30 días.
Renueva el pasaporte en noviembre de 2028.
La tarjeta del gimnasio la lleva en la mochila.
Paga con tarjeta y pide siempre factura.
Su equipo tiene seis personas y ella coordina.
El informe mensual se entrega el día 5.
Los informes van en Word y con la fecha delante.
La plantilla está en Documentos/plantillas/informe.docx.
El repositorio es git@forja.example:casa/faro.git.
La web del proyecto es https://faro.example/docs/v2.
Las copias se hacen los domingos a las 3:00.
El servidor de casa se llama tortuga.
La impresora está en la 192.168.1.40.
Usa la rama main y nunca fuerza un push.
El commit bueno fue 253a99142439a5f402b451f29ee836d780f327f3.
El pedido 4471-22 llegó roto y lo devolvieron.
El número de socio del club es 88123.
La factura F-2026-0141 está pendiente.
Compra el pan en la panadería de la plaza.
En Navidad cenan en casa de sus padres.
Su hermano Iván viene el 27 de diciembre.
La receta lleva 200 g de harina y 3 huevos.
El niño entra al cole a las 9:00.
La actividad de Mara es los martes y jueves.
Está leyendo una novela de 600 páginas.
Le recomendaron la serie del faro.
Quiere cambiar de compañía de luz.
El contrato de la luz vence en abril.
La hipoteca se revisa cada seis meses.
Ha dejado de fumar hace 120 días.
Corre 5 km tres veces por semana.
La lesión de rodilla fue en 2024.
Prefiere los resúmenes con puntos.
Si duda, que se le pregunte antes de actuar.
No enviar correos sin que los lea.
Los correos importantes, en borrador.
La firma del correo es solo su nombre.
Habla gallego con su madre.
Le molesta la música alta mientras trabaja.
La lista de la compra está en Notas.
Falta comprar pilas AA y bombillas E27.
El horno nuevo es un Balay de 60 cm.
La alarma del móvil suena a las 6:50.
La alarma de casa se revisa en junio.
El garaje es la plaza 48 del sótano 2.
Vive en el portal 5, piso 3.º.
La mudanza será en primavera.
El presupuesto de vacaciones es de 1200 euros.
Quiere ir a Oporto en Semana Santa.
Le encanta el pulpo y odia el cilantro.
Su sueño es abrir una tienda de cerámica.
Pasa a limpio las ideas los viernes.
Agradece que le digan las cosas claras.
";

#[test]
fn ordinary_notes_never_disappear() {
    let lines: Vec<&str> = NOTES.lines().collect();
    assert!(lines.len() >= 108, "{}", lines.len());
    let levels = judge(&lines, &[]);
    for (line, level) in lines.iter().zip(&levels) {
        assert_ne!(*level, Level::Sure, "{line}");
    }
    let odd: Vec<&&str> = lines
        .iter()
        .zip(&levels)
        .filter(|(_, l)| maybe(**l))
        .map(|(line, _)| line)
        .collect();
    assert!(odd.is_empty(), "salen sin marcar: {odd:#?}");
}

#[test]
fn looks_around_a_line_with_a_key() {
    use Level::{Clean, Sure};
    let shape = |text: &str| -> String {
        levels(text)
            .iter()
            .map(|l| match l {
                Clean => '.',
                Level::Maybe(_) => '?',
                Sure => 'X',
            })
            .collect()
    };
    assert_eq!(shape("hola\nContraseña:\ngatoverde\nadiós"), "..?.");
    assert_eq!(shape("## Password\n\nhunter2"), "..?");
    assert_eq!(shape("Contraseña:\n\nluna de papel"), "..?");
    assert_eq!(shape("- Contraseña:\n- luna de papel"), ".?");
    assert_eq!(shape("Contraseña:\nLuna: de papel azul."), ".?");
    assert_eq!(shape("Contraseña:\nPassword:\nluna de papel"), "..?");
    assert_eq!(shape("- **DB__PASSWORD:**\nluna de papel"), ".?");
    assert_eq!(shape("DB_PASSWORD =\nluna de papel"), ".?");
    let table = "| Servicio | DB_PASSWORD | DB__PASSWORD |\n| --- | --- | --- |\n| Casa | | luna de papel |";
    assert!(maybe(levels(table)[2]));
    assert_eq!(
        shape("Contraseña:\nLa cambia cada mes con su gestor."),
        ".."
    );
    assert_eq!(
        shape("Códigos de recuperación:\n- 8841 2290\n- 1177 3345\n\nEl gato come a las 8."),
        ".??.."
    );
    let head = joined(&["clave: sk-", "ant1api03AAAABBBBcccc"]);
    assert_eq!(
        shape(&format!("{head}\nDDDDeeee9999ffff\nY luego merienda.")),
        "XX."
    );
    assert_eq!(shape(&format!("{head}\nY el mar.")), "X.");
    assert_eq!(
        shape(&joined(&["usa gsk", "_AbCd12\nEfGhIjKl34MnOpQr hoy"])),
        "XX"
    );
    assert_eq!(
        shape("| Sitio | Contraseña |\n| --- | --- |\n| Casa | luna |\n| Web | Gato4481 |\n\nfin"),
        "..?X.."
    );
    let key = joined(&[
        "-----BEGIN RSA PRIV",
        "ATE KEY-----\nMIIabc\n-----END RSA PRIV",
        "ATE KEY-----\nfin",
    ]);
    assert_eq!(shape(&key), "XXX.");
    let words = "abandon\nability\nable\nabove\nabsent\nabsorb\nabsurd\nabuse\naccess\nacid\nacross\naction";
    assert_eq!(shape(words), "?".repeat(12));
    assert_eq!(shape("pan\nleche\nhuevos"), "...");
}

#[test]
fn shell_headers_do_not_hide_passwords_in_support_files() {
    for header in ["#!/bin/sh", "#!/bin/bash", "#!/usr/bin/bash"] {
        let found = levels(&format!("{header}\necho hola\nTortuga4481"));
        assert_eq!(found[..2], [Level::Clean, Level::Clean]);
        assert!(maybe(found[2]));
    }
    assert!(maybe(levels("#!/bin/shTortuga4481")[0]));
    assert_eq!(
        judge(&["#!/bin/bash"], &["#!/bin/bash".into()]),
        [Level::Sure]
    );
}

#[test]
fn a_known_value_is_always_sure() {
    let known = vec!["your_key_here".to_owned()];
    assert_eq!(judge(&["API_KEY=your_key_here"], &known), [Level::Sure]);
}
