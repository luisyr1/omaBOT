import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "modelo.js" as Modelo

// Tu bot principal en la barra: la mascota con su estado y, al lado, cuántas cosas te esperan.
// Pulsar abre el panel; con el botón derecho o el central, omaBOT.
Panel {
  id: root
  moduleName: "omabot.coordi"
  ipcTarget: "omabot.coordi"

  /** El servicio compartido (Service.qml). Llega después que la barra: se vuelve a buscar. */
  property var servicio: null
  readonly property var vista: servicio ? servicio.vista : Modelo.vacio()
  readonly property int total: vista.total
  readonly property var aspecto: servicio ? servicio.aspecto : Modelo.COORDI

  readonly property bool acceptsUnderFullscreen: true
  property bool underFullscreen: false
  readonly property bool animada: !Style.reduceMotion && !underFullscreen
    && !(bar && (bar.barHidden || bar.sessionLocked))

  readonly property bool vertical: bar ? bar.vertical : false
  readonly property int grosor: bar ? bar.barSize : Style.bar.sizeHorizontal
  // Una barra transparente se lee sobre el fondo de pantalla: manda su color de texto.
  readonly property color fondoBarra: bar && bar.transparent
    ? (barForeground.hslLightness > 0.5 ? "#000000" : "#ffffff") : Commons.Color.bar.background

  readonly property string estado: servicio && servicio.sinInstalar ? textos.t("estado.sinInstalar")
    : vista.incompatible ? textos.t("estado.incompatible")
    : textos.t("estado." + vista.postura)
  /** El nombre del bot principal: para empezar un texto y para dentro de una frase. */
  readonly property string nombre: servicio && servicio.nombre || textos.t("asistente")
  readonly property string nombreEnFrase: servicio && servicio.nombre || textos.t("asistenteEnFrase")
  readonly property string resumen: total > 0
    ? textos.tn("teEsperan", total).arg(Commons.I18n.formatNumber(total)) : estado

  /** Con el panel abierto, a dónde mira la mascota: a lo que se escribe o al centro del panel. */
  readonly property var foco: {
    if (!opened) return null
    var dentro = panel.loadedContent
    var punto = dentro ? dentro.mirado : Qt.point(panel.contentWidth / 2, 0)
    var ancla = panel.anchorScreenPos
    return Modelo.direccion(bar ? bar.position : "top",
      [ancla.x + panel.anchorW / 2, ancla.y + panel.anchorH / 2],
      [panel.cardOrigin.x + panel.padding + punto.x, panel.cardOrigin.y + panel.padding + punto.y])
  }

  function buscaServicio() {
    var s = bar && bar.shell ? bar.shell.serviceFor("omabot.coordi") : null
    if (s) servicio = s
    else if (busca.intentos < 20) busca.start()
  }

  implicitWidth: boton.implicitWidth
  implicitHeight: boton.implicitHeight

  onBarChanged: buscaServicio()
  Component.onCompleted: buscaServicio()
  onOpenedChanged: if (opened && servicio) servicio.reintenta()

  // La barra puede montarse antes que el servicio. Se rinde a los diez segundos.
  Timer {
    id: busca
    property int intentos: 0
    interval: 500
    onTriggered: { intentos++; root.buscaServicio() }
  }

  Translations { id: textos; directory: Qt.resolvedUrl("i18n") }

  Connections {
    target: root.servicio
    function onNuevoPendiente() { mascota.avisa() }
    function onDecidido(id, fin) { if (fin.que === "done") mascota.alivia() }
  }

  WidgetButton {
    id: boton
    anchors.fill: parent
    bar: root.bar
    labelVisible: false
    hasVisualContent: true
    tooltipText: root.nombre + " · " + root.resumen
    fixedWidth: root.vertical ? -1 : mascota.width + hueco.crece + Style.space(12)
    fixedHeight: root.vertical ? mascota.height + hueco.crece + Style.space(12) : -1
    onPressed: function(b) {
      if (b === Qt.LeftButton) root.toggle()
      else if (root.servicio) root.servicio.abre()
    }

    Mascota {
      id: mascota
      height: Math.round(Math.min(root.grosor - 5, Style.space(21)))
      width: implicitWidth
      anchoMaximo: root.vertical ? root.grosor - 4 : height * 1.35
      x: root.vertical ? Math.round((parent.width - width) / 2) : Style.space(6)
      y: root.vertical ? Style.space(6) : Math.round((parent.height - height) / 2)
      postura: root.vista.postura
      viva: root.animada
      foco: root.foco
      encima: boton.tooltipHovered
      pulsada: boton.pressScale < 1
      aspecto: root.aspecto
      fondo: root.hexDe(root.fondoBarra)
      apagado: Qt.alpha(root.barForeground, 0.5)
    }

    // El hueco del número se abre y se cierra; el número, dentro.
    Item {
      id: hueco
      readonly property bool lleno: root.total > 0
      readonly property real crece: (root.vertical ? numero.implicitHeight : numero.implicitWidth + Style.space(4)) * abierto
      x: root.vertical ? 0 : mascota.x + mascota.width
      y: root.vertical ? mascota.y + mascota.height : 0
      width: root.vertical ? parent.width : crece
      height: root.vertical ? crece : parent.height
      opacity: abierto
      property real abierto: lleno ? 1 : 0
      Behavior on abierto {
        NumberAnimation {
          duration: Style.duration(hueco.lleno ? 180 : 120)
          easing.type: Easing.Bezier
          easing.bezierCurve: Style.easeOut
        }
      }

      Texto {
        id: numero
        // Al vaciarse conserva el último número mientras se cierra.
        property string ultimo: ""
        readonly property string ahora: root.total > 0 ? Modelo.contador(root.total) : ""
        onAhoraChanged: if (ahora !== "") ultimo = ahora
        Component.onCompleted: ultimo = ahora
        anchors.verticalCenter: root.vertical ? undefined : parent.verticalCenter
        x: root.vertical ? (parent.width - width) / 2 : Style.space(4)
        text: ultimo
        color: root.bar ? root.bar.urgent : Commons.Color.urgent
        font.family: boton.fontFamily
        font.bold: true
        elide: Text.ElideNone
        renderType: Text.NativeRendering
      }
    }
  }

  function hexDe(c) {
    var dos = function(v) { return ("0" + Math.round(v * 255).toString(16)).slice(-2) }
    return "#" + dos(c.r) + dos(c.g) + dos(c.b)
  }

  KeyboardPanel {
    id: panel
    anchorItem: boton
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: panel.loadedContent ? panel.loadedContent.campo : null
    contentWidth: panel.fittedContentWidth(Style.space(380))
    contentHeight: panel.fittedContentHeight(panel.loadedContentHeight)

    // Se construye al abrirlo por primera vez.
    content: Contenido {
      servicio: root.servicio
      vista: root.vista
      strings: textos
      estado: root.estado
      resumen: root.resumen
      nombre: root.nombre
      nombreEnFrase: root.nombreEnFrase
      abierto: root.opened
      altoMaximo: panel.availableCardHeight - panel.verticalContentInset
      viva: !Style.reduceMotion && root.opened
      aspecto: root.aspecto
      fondo: root.hexDe(Commons.Color.popups.background)
      onCerrar: root.close()
    }
  }
}
