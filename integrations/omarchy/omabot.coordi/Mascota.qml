import QtQuick
import QtQuick.Shapes
import "modelo.js" as Modelo
import "mascota.js" as Dibujo

// Una mascota de omaBOT, dibujada con vectores. Su reloj solo corre mientras algo se mueve de
// verdad: al asentarse se para, y entre golpe y golpe solo queda un temporizador de un disparo.
// En reposo, apagada, o con `viva` a false, no hay ninguno.
Item {
  id: mascota

  /** Forma, estilo, ojos, mirada, accesorio y color, ya validados (modelo.js). */
  property var aspecto: Modelo.COORDI
  property string postura: "apagada"
  /** false: nada se mueve (movimiento reducido, barra oculta, pantalla bloqueada). */
  property bool viva: true
  property bool encima: false
  property bool pulsada: false
  /** A dónde mira con el panel abierto, [x, y] de -1 a 1; null si está cerrado. */
  property var foco: null
  property string fondo: "#101315"
  /** Color del contorno sin daemon. */
  property color apagado: "#707880"
  /** Lo más ancha que puede ser: las formas anchas se encogen para caber. */
  property real anchoMaximo: height * 1.35

  readonly property bool apagada: postura === "apagada"
  readonly property var f: Dibujo.figura(aspecto, anchoMaximo, height)
  readonly property bool solida: aspecto.estilo === "solido"
  readonly property string tinta: Dibujo.sobreFondo(aspecto.color, fondo)
  readonly property color tintaOjos: apagada ? apagado : solida ? Dibujo.colorOjos(tinta, fondo) : tinta
  readonly property color relleno: apagada ? "transparent"
    : Qt.alpha(tinta, solida ? 1 : aspecto.estilo === "mixto" ? 0.35 : 0.1)
  readonly property var tonos: ({
    cuerpo: tinta,
    prenda: Dibujo.colorPrenda(tinta, fondo),
    almohadilla: Dibujo.mezclaColor(tinta, "#ffffff", 0.8),
    tela: solida ? Dibujo.mezclaColor(tinta, Dibujo.TINTA, 0.5) : tinta,
    ojos: tintaOjos,
    corte: Dibujo.TINTA
  })

  property var cuerpo: null
  /** La postura que se ve, y lo que sale de ella. */
  property var p: Dibujo.reposo(postura)
  property var m: [1, 0, 0, 1, 0, 0]
  property string ojos: ""
  property string cejas: ""
  property double ultimo: 0

  implicitHeight: 20
  implicitWidth: Math.ceil((f.x1 - f.x0) * f.k)

  /** Solo escribe lo que se va a notar: lo demás no repinta la barra. */
  function pinta() {
    if (!cuerpo) return
    var q = Dibujo.aPixeles(cuerpo.pose, Math.max(0.05, f.k))
    if (JSON.stringify(q) === JSON.stringify(p) && ojos !== "") return
    p = q
    dibuja()
  }

  function dibuja() {
    var nueva = Dibujo.matriz(f, p)
    if (String(nueva) !== String(m)) m = nueva
    var c = Dibujo.cara(f, p)
    ojos = c.ojos
    cejas = c.cejas
  }

  function despierta() {
    if (!cuerpo) return
    golpe.stop()
    if (!viva) {
      reloj.stop()
      cuerpo.planta()
      pinta()
    } else if (!reloj.running) {
      ultimo = Date.now()
      reloj.start()
    }
  }

  /** Algo nuevo te espera: otro saltito aunque ya estuviera esperando. */
  function avisa() {
    if (!cuerpo || cuerpo.nombre !== "espera") return
    cuerpo.golpes = 0
    cuerpo.salta(9)
    despierta()
  }

  /** Un salto de alegría: ha recibido lo que le has escrito. */
  function celebra() {
    if (!cuerpo || apagada) return
    cuerpo.salta(12)
    despierta()
  }

  /** Has resuelto algo que esperaba: un suspiro. */
  function alivia() {
    if (!cuerpo || apagada || !viva) return
    cuerpo.alivia()
    despierta()
  }

  // Sin animaciones no sigue nada con la mirada: se queda en su postura.
  function mira() {
    return !!cuerpo && cuerpo.atiende(viva ? foco : null)
  }

  function viste() {
    if (!cuerpo) return
    cuerpo.conRasgo = f.partes.some(function(q) { return q.vaiven >= 0.3 })
    dibuja()
  }

  Component.onCompleted: {
    cuerpo = new Dibujo.Cuerpo(postura)
    cuerpo.encima = encima
    mira()
    viste()
    pinta()
    if (cuerpo.pausa() > 0) despierta()
  }
  onFChanged: viste()
  onPosturaChanged: if (cuerpo && cuerpo.pon(postura)) despierta()
  onVivaChanged: { mira(); despierta() }
  onFocoChanged: if (mira()) despierta()
  onEncimaChanged: if (cuerpo) { cuerpo.raton(encima); if (viva) despierta() }
  onPulsadaChanged: if (cuerpo) { cuerpo.pulsa(pulsada); if (viva) despierta() }

  Timer {
    id: reloj
    interval: 33
    repeat: true
    onTriggered: {
      var ahora = Date.now()
      mascota.cuerpo.paso((ahora - mascota.ultimo) / 1000)
      mascota.ultimo = ahora
      mascota.pinta()
      if (!mascota.cuerpo.quieta()) return
      stop()
      var pausa = mascota.cuerpo.pausa()
      if (pausa > 0) {
        golpe.interval = pausa * 1000
        golpe.start()
      }
    }
  }

  Timer {
    id: golpe
    onTriggered: {
      mascota.cuerpo.late()
      mascota.despierta()
    }
  }

  // Lo que lleva puesto: cada parte gira alrededor de donde se une al cuerpo.
  component Rasgo: Repeater {
    id: rasgo
    property bool delante: false
    model: mascota.apagada ? [] : mascota.f.partes.filter(function(q) { return !!q.delante === delante })

    Item {
      id: parte
      required property var modelData
      readonly property var giro: Dibujo.parte(modelData, mascota.p)
      width: 100
      height: 100
      transform: [
        Rotation { origin.x: parte.modelData.pivote[0]; origin.y: parte.modelData.pivote[1]; angle: parte.giro[0] },
        Translate { x: parte.giro[1]; y: parte.giro[2] }
      ]

      // En macizo, tapa la junta con el cuerpo cuando gira.
      Rectangle {
        visible: mascota.solida && !!parte.modelData.junta
        width: 2 * (parte.modelData.junta || 0)
        height: 16
        radius: 8
        x: parte.modelData.pivote[0] - width / 2
        y: parte.modelData.pivote[1] - 3
        color: mascota.tinta
      }

      Repeater {
        model: parte.modelData.trazos

        Shape {
          id: trazo
          required property var modelData
          readonly property bool piel: !!modelData.piel
          width: 100
          height: 100
          preferredRendererType: Shape.CurveRenderer

          ShapePath {
            fillColor: trazo.piel ? mascota.relleno
              : trazo.modelData.relleno ? mascota.tonos[trazo.modelData.relleno] : "transparent"
            strokeColor: trazo.piel ? mascota.tinta
              : trazo.modelData.trazo ? mascota.tonos[trazo.modelData.trazo] : "transparent"
            strokeWidth: trazo.piel ? 5 : trazo.modelData.trazo ? trazo.modelData.grosor : -1
            capStyle: ShapePath.RoundCap
            joinStyle: ShapePath.RoundJoin
            PathSvg { path: trazo.modelData.d }
          }
        }
      }
    }
  }

  Item {
    id: lienzo
    readonly property real k: mascota.f.k
    width: 100
    height: 100
    // Centrada en el hueco; lo que sobra es aire para estirarse y saltar.
    x: mascota.width / 2 - (mascota.f.x0 + mascota.f.x1) / 2 * k
    y: (mascota.height + (mascota.f.suelo - mascota.f.y0) * k) / 2 - (mascota.f.suelo - 0.5) * k
    transform: Scale { xScale: lienzo.k; yScale: lienzo.k }

    // Sombra de contacto: al saltar encoge.
    Rectangle {
      visible: mascota.f.grande && !mascota.apagada
      x: 50 - width / 2
      y: mascota.f.suelo
      width: 58 * (1 - Math.min(1, -mascota.p.y / 34) * 0.45)
      height: 5
      radius: 2.5
      color: "#000000"
      opacity: 0.22
    }

    Item {
      width: 100
      height: 100
      transform: Matrix4x4 {
        matrix: Qt.matrix4x4(mascota.m[0], mascota.m[2], 0, mascota.m[4],
                             mascota.m[1], mascota.m[3], 0, mascota.m[5],
                             0, 0, 1, 0,
                             0, 0, 0, 1)
      }

      Rasgo {}

      Shape {
        width: 100
        height: 100
        preferredRendererType: Shape.CurveRenderer

        ShapePath {
          fillColor: mascota.relleno
          strokeColor: mascota.apagada ? mascota.apagado : mascota.solida ? "transparent" : mascota.tinta
          strokeWidth: mascota.apagada ? Math.max(3.5, 1.5 / mascota.f.k) : mascota.solida ? -1 : 5
          joinStyle: ShapePath.RoundJoin
          PathSvg { path: mascota.f.d }
        }
      }

      Shape {
        width: 100
        height: 100
        preferredRendererType: Shape.CurveRenderer

        ShapePath {
          fillColor: mascota.tintaOjos
          strokeWidth: -1
          PathSvg { path: mascota.ojos }
        }
        ShapePath {
          fillColor: "transparent"
          strokeColor: mascota.cejas === "" ? "transparent" : mascota.tintaOjos
          strokeWidth: 2.8 * mascota.f.ek
          capStyle: ShapePath.RoundCap
          PathSvg { path: mascota.cejas === "" ? "M0 0" : mascota.cejas }
        }
      }

      Rasgo { delante: true }
    }
  }
}
