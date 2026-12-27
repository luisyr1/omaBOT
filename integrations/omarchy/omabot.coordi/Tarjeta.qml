import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "modelo.js" as Modelo

// Lo que espera una decisión, de uno en uno: la acción completa y los botones. Qué se puede hacer
// aquí lo dice el daemon (`tarjeta.puede`); lo demás se enseña y se decide en omaBOT.
FocusScope {
  id: root

  property var servicio: null
  property var strings
  property var vista
  readonly property var tarjetas: vista.tarjetas
  property bool abierto: false
  property color texto
  property color tenue
  /** El alto visible del panel: lo que no cabe entero en él no se puede permitir. */
  property real hueco: 0
  /** Cambia con todo lo que mueve los botones por la pantalla, aparte de lo de aquí. */
  property string entorno: ""

  /** La que se está viendo. No cambia sola: ni al llegar otra ni al resolverse esta. */
  property var actual: null
  /** Cómo ha acabado la última, hasta pasar a la siguiente: { que, texto }. */
  property var fin: null
  /** Por qué no ha contado una pulsación o no se ha enviado: una clave de «tarjeta.aviso.*». */
  property string aviso: ""
  /** Lo que se ha pedido decidir desde esta pantalla. */
  property var pedida: null
  /** omaBOT no ha querido que se decida desde aquí. */
  property string soloApp: ""

  /** Una decisión tomada aquí ha llegado. */
  signal resuelta()
  signal abrir(string bot)
  /** El teclado sigue por delante (1) o por detrás (-1). */
  signal sale(int paso)
  /** Hay que ver la tarjeta entera. */
  signal mostrar()

  /** Lo que ocupa entera, con todos sus botones. No cuenta la nota de que no cabe: sería un bucle. */
  readonly property real alto: botones.y
    + Style.space(38) + Style.space(80)
  /** Está toda en la parte del panel que se ve. */
  property bool enVista: true

  readonly property int puesto: indiceDe(actual ? actual.id : "")
  readonly property int quedan: tarjetas.length
  readonly property bool enviando: !!servicio && servicio.decidiendo !== ""
  readonly property bool incompleta: !!actual && (actual.incompleta || accion.truncated || alto > hueco)
  readonly property string puede: {
    if (!actual || soloApp === actual.id) return "open"
    return incompleta && actual.puede === "decide" ? "deny" : actual.puede
  }

  implicitHeight: cuerpo.implicitHeight
  visible: actual !== null || fin !== null

  function indiceDe(id) {
    for (var i = 0; i < vista.tarjetas.length; i++) if (vista.tarjetas[i].id === id) return i
    return -1
  }

  function pon(t) {
    // Los datos llegan enteros cada vez: sin nada nuevo no se rehacen los botones bajo el ratón.
    if (!t || !actual || t.id !== actual.id || t.huella !== actual.huella || t.nombre !== actual.nombre) actual = t
  }

  /** Han llegado datos nuevos. */
  function repasa() {
    var tarjetas = vista.tarjetas
    if (!vista.conectado) {
      // No se sabe qué ha sido de ella: no se da por resuelta. Al volver, saldrá si sigue esperando.
      pon(null)
      return
    }
    if (actual) {
      var i = indiceDe(actual.id)
      if (i >= 0) {
        if (tarjetas[i].huella !== actual.huella) aviso = "cambiada"
        pon(tarjetas[i])
        return
      }
      // Si es la que se está decidiendo aquí, su desenlace viene de camino.
      if (pedida && pedida.id === actual.id) return
      acaba(actual.caduca > 0 && actual.caduca <= Date.now() ? "expired" : "gone", "", actual, "")
      return
    }
    if (!fin && tarjetas.length > 0) pon(tarjetas[0])
  }

  function acaba(que, respuesta, t, elegido) {
    var clave = que === "done" ? elegido : que === "gone" && respuesta !== "" ? "otroCon" : que
    fin = { que: que, texto: Modelo.conNombre(strings.t("fin." + clave), que === "done" ? t.nombre || strings.t("alguien") : respuesta) }
    aviso = ""
    // Quien iba con el teclado sigue en la tarjeta.
    var conFoco = root.activeFocus
    pon(null)
    if (conFoco) enfoca()
  }

  function mueve(pasos) {
    if (enviando || quedan === 0) return
    fin = null
    aviso = ""
    pon(tarjetas[((puesto < 0 ? 0 : puesto + pasos) + quedan) % quedan])
    enfoca()
    mostrar()
  }

  /** El foco, a la tarjeta y no a un botón: Intro no decide nada hasta elegir uno. */
  function enfoca() { yo.forceActiveFocus() }

  /** Lo que se recorre con el teclado, en orden. */
  function paradas() {
    var lista = [yo]
    var mira = function(i) {
      if (!i.visible) return
      if (i.activeFocusOnTab) lista.push(i)
      else for (var n = 0; n < i.children.length; n++) mira(i.children[n])
    }
    mira(cuerpo)
    return lista
  }
  /** Se llega desde abajo: al último botón. */
  function enfocaFinal() { paradas().pop().forceActiveFocus() }

  /** Tab, Mayús+Tab y las flechas recorren los botones; al pasarse, se sale. */
  function recorre(paso) {
    var lista = paradas()
    var va = 0
    for (var n = 1; n < lista.length; n++) if (lista[n].activeFocus) va = n
    va += paso
    if (va < 0 || va >= lista.length) sale(paso)
    else lista[va].forceActiveFocus()
  }
  Keys.onTabPressed: recorre(1)
  Keys.onBacktabPressed: recorre(-1)
  Keys.onDownPressed: recorre(1)
  Keys.onUpPressed: recorre(-1)
  Item { id: yo; focus: true }

  /** Una pulsación, una decisión. `raton`: vino del ratón. */
  function decide(que, raton) {
    if (!actual || !servicio || enviando) return
    if (!guardia.vale(Date.now(), raton) || !enVista) {
      aviso = "pronto"
      mostrar()
      return
    }
    if (que === "permitir" ? puede !== "decide" : puede === "open") return
    if (actual.caduca > 0 && actual.caduca <= Date.now()) {
      acaba("expired", "", actual, "")
      return
    }
    aviso = ""
    var va = { id: actual.id, que: que, tarjeta: actual }
    pedida = va
    if (!servicio.decide(actual, que)) pedida = null
  }

  onVistaChanged: repasa()
  Component.onCompleted: repasa()
  onAbiertoChanged: {
    if (abierto) return
    // Al volver a abrirlo no quedan restos.
    fin = null
    aviso = ""
    pon(null)
    Qt.callLater(repasa)
  }

  // Tarjeta, contenido y sitio. Con la hora de cada cambio basta: no hay ningún temporizador.
  property var guardia: new Modelo.Guardia()
  readonly property string clave: [abierto, actual ? actual.id + actual.huella : "", puede, Math.round(x), Math.round(y),
    Math.round(botones.y), Math.round(cuerpo.implicitHeight), Math.round(width), entorno].join("|")
  onClaveChanged: guardia.cambia(clave, Date.now())

  Connections {
    target: root.servicio
    function onDecidido(id, r) {
      if (!root.pedida || root.pedida.id !== id) return
      var va = root.pedida
      root.pedida = null
      if (r.que === "done" || r.que === "gone" || r.que === "expired" || r.que === "unknown") {
        root.acaba(r.que, r.respuesta, va.tarjeta, va.que)
        if (r.que === "done") root.resuelta()
      } else {
        root.aviso = r.que
        if (r.que === "app") root.soloApp = id
        root.repasa()
      }
    }
  }

  // Un botón que solo cuenta pulsaciones nuevas: mantener Intro no decide.
  component Boton: Item {
    id: boton
    property alias text: dentro.text
    property bool decisivo: true
    signal pulsado(bool raton)
    activeFocusOnTab: visible
    implicitHeight: Math.max(Style.space(32), dentro.implicitHeight)
    implicitWidth: dentro.implicitWidth
    Accessible.role: Accessible.Button
    Accessible.name: text
    Accessible.onPressAction: pulsado(false)
    // Lo que se enfoca con Tab lo atiende Qt antes que la tarjeta: hay que pedirlo aquí.
    Keys.onTabPressed: root.recorre(1)
    Keys.onBacktabPressed: root.recorre(-1)
    Keys.onPressed: function(e) {
      if (e.key !== Qt.Key_Return && e.key !== Qt.Key_Enter && e.key !== Qt.Key_Space) return
      e.accepted = true
      if (!e.isAutoRepeat) pulsado(false)
    }
    Button {
      id: dentro
      anchors.fill: parent
      bordered: true
      hasCursor: boton.activeFocus
      foreground: root.texto
      opacity: boton.decisivo && root.enviando ? 0.5 : 1
      onClicked: boton.pulsado(true)
    }
    // El foco, a la vista: aquí Intro decide.
    Rectangle {
      visible: boton.activeFocus
      anchors.fill: parent
      color: "transparent"
      radius: Style.cornerRadius
      border.width: 2
      border.color: Commons.Color.accent
    }
    // Encima del botón, que se queda con la pulsación: aquí solo se anota cuándo empezó.
    Item {
      anchors.fill: parent
      PointHandler {
        acceptedButtons: Qt.LeftButton
        onActiveChanged: if (active) root.guardia.aprieta(Date.now())
      }
    }
  }

  component Dato: Texto {
    width: parent ? parent.width : 0
    visible: text !== ""
    wrapMode: Text.Wrap
    elide: Text.ElideNone
    color: root.tenue
    font.pixelSize: Style.font.bodySmall
  }

  Column {
    id: cuerpo
    width: parent.width
    spacing: Style.space(8)

    Row {
      width: parent.width
      spacing: Style.space(6)
      Texto {
        width: parent.width - (pasa.visible ? pasa.width + parent.spacing : 0)
        anchors.verticalCenter: parent.verticalCenter
        color: root.tenue
        font.pixelSize: Style.font.bodySmall
        text: root.actual && root.quedan > 1
          ? root.strings.t("tarjeta.puesto").replace("%1", root.puesto + 1).replace("%2", root.quedan)
          : root.strings.t(root.fin ? "tarjeta.hecho" : "seccion.espera")
      }
      Row {
        id: pasa
        visible: root.actual !== null && root.quedan > 1
        spacing: Style.space(4)
        Boton { width: Style.space(32); text: "‹"; decisivo: false; Accessible.name: root.strings.t("tarjeta.anterior"); onPulsado: root.mueve(-1) }
        Boton { width: Style.space(32); text: "›"; decisivo: false; Accessible.name: root.strings.t("tarjeta.siguiente"); onPulsado: root.mueve(1) }
      }
    }

    // Cómo ha acabado.
    Texto {
      visible: root.fin !== null
      width: parent.width
      wrapMode: Text.Wrap
      elide: Text.ElideNone
      text: root.fin ? root.fin.texto : ""
      Accessible.role: Accessible.AlertMessage
      Accessible.name: text
    }
    Boton {
      visible: root.fin !== null && root.quedan > 0
      width: parent.width
      decisivo: false
      text: root.strings.tn("tarjeta.otra", root.quedan).arg(Commons.I18n.formatNumber(root.quedan))
      onPulsado: root.mueve(0)
    }

    Rectangle {
      id: ficha
      visible: root.actual !== null
      width: parent.width
      height: dentro.implicitHeight + 2 * Style.space(10)
      radius: Style.cornerRadius
      color: Qt.alpha(root.texto, 0.05)
      border.width: yo.activeFocus ? 2 : 1
      border.color: yo.activeFocus ? Commons.Color.accent : Qt.alpha(root.texto, 0.16)

      Column {
        id: dentro
        x: Style.space(10)
        y: Style.space(10)
        width: parent.width - 2 * x
        spacing: Style.space(6)

        Texto {
          width: parent.width
          wrapMode: Text.Wrap
          elide: Text.ElideNone
          font.bold: true
          text: root.actual ? Modelo.conNombre(root.strings.t(root.actual.permiso ? "tarjeta.permiso" : "tarjeta.pregunta"), root.actual.nombre || root.strings.t("alguien")) : ""
        }
        Dato {
          text: !root.actual || !root.actual.permiso ? ""
            : root.strings.t("riesgo." + (root.actual.riesgo || "sin")) + (root.actual.efecto ? " · " + root.strings.t("efecto." + root.actual.efecto) : "")
          color: root.actual && root.actual.riesgo === "low" ? root.tenue : Commons.Color.urgent
        }
        Dato { text: root.actual ? root.actual.resumen : ""; color: root.texto; font.pixelSize: Style.font.body }

        // La acción, tal cual.
        Rectangle {
          width: parent.width
          height: accion.height + 2 * Style.space(8)
          radius: Style.cornerRadius
          color: root.actual && root.actual.permiso ? Qt.alpha(root.texto, 0.07) : "transparent"
          Texto {
            id: accion
            x: root.actual && root.actual.permiso ? Style.space(8) : 0
            y: Style.space(8)
            width: parent.width - 2 * x
            wrapMode: Text.Wrap
            maximumLineCount: 16
            text: root.actual ? root.actual.accion : ""
            // Sin ligaduras: «!=» o «//» se leen como se escriben.
            font.features: ({ liga: 0, calt: 0, dlig: 0 })
            font.family: root.actual && root.actual.permiso ? "monospace" : Style.font.family
          }
        }

        Dato {
          text: root.actual && root.actual.pide ? root.strings.t("tarjeta.pide").replace("%1", function() { return root.actual.pide }) : ""
          color: root.texto
        }
        Dato {
          text: root.actual && root.actual.carpeta ? root.strings.t("tarjeta.carpeta").replace("%1", function() { return root.actual.carpeta }) : ""
          color: root.texto
        }
        Repeater {
          model: root.actual ? root.actual.opciones : []
          Dato { required property string modelData; text: "· " + modelData; color: root.texto }
        }
        Repeater {
          model: root.actual ? root.actual.avisos : []
          Dato { required property string modelData; text: "⚠ " + modelData; color: root.texto }
        }
        Dato { text: root.actual && root.actual.tarea ? root.strings.t("tarjeta.tarea").replace("%1", function() { return root.actual.tarea }) : "" }
        Dato { text: root.actual && root.actual.dice ? root.strings.t("tarjeta.dice").replace("%1", function() { return root.actual.dice }) : "" }
        Dato { text: root.actual && root.actual.porque ? root.strings.t("tarjeta.porque").replace("%1", function() { return root.actual.porque }) : "" }
        Dato {
          text: root.actual && root.actual.caduca > 0
            ? root.strings.t("tarjeta.caduca").replace("%1", Qt.formatDateTime(new Date(root.actual.caduca),
              root.actual.caduca - Date.now() > 72000000 ? "d/M HH:mm" : "HH:mm")) : ""
        }
        Column {
          id: botones
          width: parent.width
          topPadding: Style.space(4)
          spacing: Style.space(6)

          // Por qué no se puede todo desde aquí.
          Dato {
            color: root.texto
            text: !root.actual || root.puede === "decide" ? ""
              : root.strings.t(root.soloApp === root.actual.id ? "tarjeta.aviso.app"
                : !root.actual.permiso ? "tarjeta.contesta"
                : root.incompleta ? "tarjeta.noCabe"
                : root.puede === "deny" ? "tarjeta.soloDenegar" : "tarjeta.enApp")
          }
          Row {
            visible: root.puede !== "open"
            width: parent.width
            spacing: Style.space(6)
            Boton {
              width: (parent.width - parent.spacing) / 2
              text: root.strings.t("tarjeta.denegar")
              onPulsado: function(raton) { root.decide("denegar", raton) }
            }
            Boton {
              visible: root.puede === "decide"
              width: (parent.width - parent.spacing) / 2
              text: root.strings.t("tarjeta.permitir")
              onPulsado: function(raton) { root.decide("permitir", raton) }
            }
            Boton {
              visible: root.puede === "deny"
              width: (parent.width - parent.spacing) / 2
              decisivo: false
              text: root.strings.t("tarjeta.ver")
              onPulsado: root.abrir(root.actual.bot)
            }
          }
          Boton {
            visible: root.puede === "open"
            width: parent.width
            decisivo: false
            text: root.strings.t("tarjeta.ver")
            onPulsado: root.abrir(root.actual ? root.actual.bot : "")
          }
        }
      }
    }

    Dato {
      text: root.enviando ? root.strings.t("tarjeta.enviando") : root.aviso !== "" ? root.strings.t("tarjeta.aviso." + root.aviso) : ""
      color: root.enviando ? root.tenue : Commons.Color.urgent
      Accessible.role: Accessible.AlertMessage
      Accessible.name: text
    }
  }
}
