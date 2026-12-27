import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "modelo.js" as Modelo

// El panel: qué hace tu bot principal, qué te espera, quién trabaja y un campo para escribirle.
// Lo sencillo se decide en su tarjeta (Tarjeta.qml); lo demás, en omaBOT.
FocusScope {
  id: root

  property var servicio: null
  property var vista
  property var strings
  property string estado: ""
  property string resumen: ""
  property string nombre: ""
  property string nombreEnFrase: ""
  property bool abierto: false
  property bool viva: true
  property var aspecto
  property string fondo
  property alias campo: campo
  /** Lo último que pasó con un mensaje: "", "enviando", "enviado", "lleno" o lo de Service.qml. */
  property string aviso: ""

  signal cerrar()

  readonly property color texto: Commons.Color.popups.text
  readonly property color tenue: Qt.alpha(texto, 0.8)
  readonly property bool escribe: campo.text !== ""
  /** Lo que mira la mascota de la barra, en coordenadas del panel: el cursor o el centro. */
  readonly property point mirado: {
    if (!escribe || !campo.visible) return Qt.point(width / 2, height / 2)
    var c = campo.cursorRectangle
    var _ = columna.implicitHeight + rollo.contentY
    return campo.mapToItem(root, Math.min(c.x, campo.width), c.y)
  }

  implicitHeight: columna.implicitHeight
  /** Lo más alto que puede ser el panel sin desplazarse; 0 si no se sabe. */
  property real altoMaximo: 0

  function envia() {
    var que = servicio ? servicio.envia(campo.text) : ""
    if (que === "") return
    aviso = que
    if (que === "enviando") campo.text = ""
  }

  function abre(bot) {
    if (servicio) servicio.abre(bot)
    cerrar()
  }

  onAbiertoChanged: if (!abierto) aviso = ""
  // El bot ha dicho algo nuevo: «Enviado» ya sobra.
  readonly property string mensaje: vista.mensaje
  onMensajeChanged: if (aviso === "enviado") aviso = ""
  Keys.onEscapePressed: cerrar()

  Connections {
    target: root.servicio
    function onEntregado() {
      if (root.abierto) root.aviso = "enviado"
      mascota.celebra()
    }
    function onDecidido(id, fin) { if (fin.que === "done") mascota.alivia() }
    function onNoEntregado(que, texto) {
      root.aviso = que
      // Que no se pierda lo escrito, sin pisar lo que ya esté escribiendo.
      if (que !== "fallido" && campo.text === "") campo.text = texto
    }
  }

  component Fila: Item {
    id: fila
    property color punto
    property string nombre
    property string detalle
    width: parent ? parent.width : 0
    implicitHeight: Style.space(24)

    Rectangle {
      id: marca
      anchors.left: parent.left
      anchors.leftMargin: Style.space(2)
      anchors.verticalCenter: parent.verticalCenter
      width: Style.space(6)
      height: width
      radius: width / 2
      color: fila.punto
    }
    Texto {
      id: quien
      anchors.left: marca.right
      anchors.leftMargin: Style.space(9)
      anchors.verticalCenter: parent.verticalCenter
      width: Math.min(implicitWidth, fila.width * 0.55)
      text: fila.nombre
    }
    Texto {
      anchors.left: quien.right
      anchors.leftMargin: Style.space(8)
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      horizontalAlignment: Text.AlignRight
      text: fila.detalle
      color: root.tenue
    }
  }

  component Seccion: Texto {
    width: parent ? parent.width : 0
    color: root.tenue
    font.pixelSize: Style.font.bodySmall
    bottomPadding: Style.space(2)
  }

  // Solo se desplaza si no cabe en la pantalla.
  Flickable {
    id: rollo
    anchors.fill: parent
    contentHeight: columna.implicitHeight
    interactive: contentHeight > height
    clip: interactive
    boundsBehavior: Flickable.StopAtBounds

    Column {
      id: columna
      width: parent.width
      spacing: Style.space(14)

      Row {
        width: parent.width
        spacing: Style.space(14)

        Mascota {
          id: mascota
          height: Style.space(68)
          width: implicitWidth
          // Mientras le escribes, te atiende y mira lo que pones.
          postura: root.escribe && root.vista.conectado ? "atenta" : root.vista.postura
          viva: root.viva
          aspecto: root.aspecto
          fondo: root.fondo
          apagado: Qt.alpha(root.texto, 0.45)
        }

        Column {
          width: parent.width - mascota.width - parent.spacing
          anchors.verticalCenter: parent.verticalCenter
          spacing: Style.space(3)

          Texto {
            width: parent.width
            text: root.nombre
            font.pixelSize: Style.font.title
            font.bold: true
          }
          Texto {
            width: parent.width
            text: root.resumen
            color: root.vista.total > 0 ? Commons.Color.urgent : root.tenue
          }
          Texto {
            visible: text !== ""
            width: parent.width
            topPadding: Style.space(3)
            text: root.vista.mensaje
            wrapMode: Text.Wrap
            maximumLineCount: 3
          }
        }
      }

      Tarjeta {
        id: tarjeta
        width: parent.width
        servicio: root.servicio
        strings: root.strings
        vista: root.vista
        abierto: root.abierto
        texto: root.texto
        tenue: root.tenue
        hueco: root.altoMaximo > 0 ? root.altoMaximo : rollo.height
        enVista: y >= rollo.contentY - 1 && y + height <= rollo.contentY + rollo.height + 1
        // El alto del panel mueve los botones con la barra abajo o a un lado.
        entorno: Math.round(columna.implicitHeight) + "|" + Math.round(rollo.height) + "|" + Math.round(rollo.contentY)
        onAbrir: function(bot) { root.abre(bot) }
        onSale: function(paso) { (paso > 0 && campo.visible ? campo : abrir).forceActiveFocus() }
        onMostrar: rollo.contentY = Math.max(0, Math.min(tarjeta.y, rollo.contentHeight - rollo.height))
      }

      Seccion {
        readonly property int resto: root.vista.decide ? root.vista.total - root.vista.tarjetas.length : 0
        visible: resto > 0
        text: root.strings.tn("yMas", resto).arg(Commons.I18n.formatNumber(resto))
      }

      // Con un `omabot` anterior no hay tarjetas: solo quién y qué clase de cosa.
      Column {
        visible: root.vista.total > 0 && !root.vista.decide
        width: parent.width

        Seccion { text: root.strings.t("seccion.espera") }
        Repeater {
          model: root.vista.pendientes.slice(0, 4)
          Fila {
            required property var modelData
            punto: Commons.Color.urgent
            nombre: modelData.nombre || root.strings.t("alguien")
            detalle: root.strings.t("pendiente." + modelData.tipo)
          }
        }
        Seccion {
          readonly property int resto: root.vista.total - Math.min(4, root.vista.pendientes.length)
          visible: resto > 0
          topPadding: Style.space(4)
          text: root.strings.tn("yMas", resto).arg(Commons.I18n.formatNumber(resto))
        }
        Seccion {
          topPadding: Style.space(4)
          text: root.strings.t("decide")
          wrapMode: Text.Wrap
        }
      }

      Column {
        visible: root.vista.recientes.length > 0 && !tarjeta.visible
        width: parent.width
        spacing: Style.space(4)

        Seccion { text: root.strings.t("seccion.antes") }
        Repeater {
          model: root.vista.recientes
          Texto {
            required property var modelData
            width: columna.width
            wrapMode: Text.Wrap
            maximumLineCount: 2
            color: root.tenue
            text: Qt.formatTime(new Date(modelData.cuando), "HH:mm") + "  " + modelData.texto
          }
        }
      }

      Column {
        visible: root.vista.conectado
        width: parent.width

        Seccion { text: root.strings.t("seccion.trabaja") }
        Repeater {
          model: root.vista.activos.slice(0, 5)
          Fila {
            required property var modelData
            punto: mascota.tinta
            nombre: modelData.nombre || root.strings.t("alguien")
            detalle: root.strings.t("estado." + modelData.postura)
          }
        }
        Seccion {
          readonly property int resto: root.vista.activos.length - 5
          visible: resto > 0
          topPadding: Style.space(4)
          text: root.strings.tn("yMas", resto).arg(Commons.I18n.formatNumber(resto))
        }
        Texto {
          visible: root.vista.activos.length === 0
          width: parent.width
          text: root.strings.t("nadie")
        }
      }

      Texto {
        visible: !root.vista.conectado
        width: parent.width
        wrapMode: Text.Wrap
        color: root.tenue
        text: Modelo.conNombre(root.strings.t(root.servicio && root.servicio.sinInstalar ? "ayuda.sinInstalar"
          : root.vista.incompatible ? "ayuda.incompatible" : "ayuda.apagada"), root.nombreEnFrase)
      }

      Column {
        width: parent.width
        spacing: Style.space(8)

        TextField {
          id: campo
          visible: root.vista.conectado
          width: parent.width
          focus: true
          foreground: root.texto
          maximumLength: 4000
          // `placeholderText` interpreta HTML, y aquí va el nombre del bot: se pinta aparte, plano.
          readonly property string ayuda: Modelo.conNombre(root.strings.t("escribe"), root.nombreEnFrase)
          Accessible.name: ayuda
          KeyNavigation.tab: abrir
          Keys.onBacktabPressed: tarjeta.visible ? tarjeta.enfocaFinal() : abrir.forceActiveFocus()
          Keys.onUpPressed: if (tarjeta.visible) tarjeta.enfocaFinal()
          KeyNavigation.down: abrir
          onAccepted: root.envia()
          onTextEdited: root.aviso = ""

          Texto {
            visible: campo.text === "" && campo.preeditText === ""
            anchors.fill: parent
            anchors.leftMargin: campo.leftPadding
            anchors.rightMargin: campo.rightPadding
            verticalAlignment: Text.AlignVCenter
            text: campo.ayuda
            color: campo.placeholderTextColor
            Accessible.ignored: true
          }
        }
        Texto {
          visible: root.aviso !== ""
          width: parent.width
          wrapMode: Text.Wrap
          color: root.aviso.indexOf("envia") === 0 ? root.tenue : Commons.Color.urgent
          font.pixelSize: Style.font.bodySmall
          text: root.aviso === "" ? "" : Modelo.conNombre(root.strings.t("aviso." + root.aviso), root.nombreEnFrase)
        }
        Button {
          id: abrir
          visible: !(root.servicio && root.servicio.sinInstalar)
          width: parent.width
          bordered: true
          focusable: true
          foreground: root.texto
          text: root.strings.t("abrir")
          KeyNavigation.backtab: campo
          Keys.onTabPressed: tarjeta.visible ? tarjeta.enfoca() : campo.forceActiveFocus()
          KeyNavigation.up: campo
          onClicked: root.abre()
        }
      }
    }
  }
}
