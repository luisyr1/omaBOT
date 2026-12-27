import QtQuick
import Quickshell
import Quickshell.Io
import "modelo.js" as Modelo

// Un solo `omabot watch --json` para todas las barras (hay una por pantalla). `omabot` se ejecuta
// siempre con lista de argumentos, sin shell, y lo que escribe la persona va por la entrada
// estándar: no aparece en la lista de procesos ni se interpreta.
Scope {
  id: servicio

  property var vista: Modelo.vacio()
  /** `omabot` no está en el PATH. */
  property bool sinInstalar: false
  /** Cómo es el bot principal. Se conserva aunque se pierda la conexión. */
  property var aspecto: Modelo.COORDI
  /** Cómo se llama el bot principal. También se conserva. */
  property string nombre: ""
  property var envios: []
  property int fallos: 0
  property double nacido: 0

  /** Ha entrado algo nuevo en «Te espera». */
  signal nuevoPendiente()
  /** Lo que se está decidiendo: el id de su tarjeta, o "". Uno a la vez, sea cual sea la pantalla. */
  readonly property string decidiendo: decision.running ? decision.tarjeta : ""
  /** En qué ha quedado una decisión (ver Modelo.desenlace). */
  signal decidido(string id, var fin)
  /** El daemon ha aceptado el mensaje. */
  signal entregado()
  /** «rechazado», «incierto» o «fallido» (ver Modelo.resultado), con lo que se escribió. */
  signal noEntregado(string que, string texto)

  // `env` da un 127 limpio si no está instalado. MALLOC_CONF es de Quickshell, no de omaBOT.
  readonly property var orden: ["env", "-u", "MALLOC_CONF", "omabot"]
  // La instalación desde el código deja `omabot` en ~/.local/bin, que la sesión puede no tener.
  readonly property var entorno: ({
    PATH: (Quickshell.env("PATH") || "/usr/bin") + ":" + Quickshell.env("HOME") + "/.local/bin"
  })

  /** Al abrir el panel: no esperes al siguiente intento. */
  function reintenta() {
    if (vigia.running) return
    otraVez.stop()
    vigia.running = true
  }

  /** "enviando", "lleno" si aún salen los anteriores, o "" si no hay nada que enviar. */
  function envia(texto) {
    var limpio = Modelo.paraEnviar(texto)
    if (limpio === "" || !vista.conectado) return ""
    if (envios.length >= Modelo.MAX_ENVIOS) return "lleno"
    var p = envio.createObject(servicio, { texto: limpio, sinEsperar: vista.sinEsperar })
    envios = envios.concat([p])
    p.running = true
    return "enviando"
  }

  /** Abre omaBOT; con el id de un bot, en su conversación, donde están sus tarjetas. */
  function abre(bot) {
    Quickshell.execDetached({ command: orden.concat(["abrir"], bot ? ["omabot://bot/" + bot] : []), environment: entorno })
  }

  /**
   * Decide la tarjeta `t`: "permitir" o "denegar". Devuelve si ha salido. `omabot decidir`
   * comprueba que siga esperando y que sea la que se veía.
   */
  function decide(t, que) {
    if (decision.running || !vista.conectado) return false
    decision.tarjeta = t.id
    decision.salida = ""
    decision.command = orden.concat(Modelo.argumentos(t, que))
    decision.running = true
    return true
  }

  Process {
    id: decision
    property string tarjeta: ""
    property string salida: ""
    environment: servicio.entorno
    stdout: SplitParser { onRead: function(linea) { decision.salida = linea } }
    onExited: {
      var fin = Modelo.desenlace(salida)
      salida = ""
      servicio.decidido(tarjeta, fin)
    }
  }

  // Por si `omabot` se quedara colgado.
  Timer {
    interval: Modelo.MAX_DECIDIENDO
    running: decision.running
    onTriggered: decision.signal(9)
  }

  Process {
    id: vigia
    running: true
    // Un `omabot` anterior no conoce --detalle y manda lo de siempre.
    command: servicio.orden.concat(["watch", "--json", "--detalle"])
    environment: servicio.entorno
    onStarted: servicio.nacido = Date.now()
    stdout: SplitParser {
      onRead: function(linea) {
        var v = Modelo.leer(linea)
        if (!v) return
        servicio.sinInstalar = false
        var mas = v.conectado && servicio.vista.conectado && v.total > servicio.vista.total
        // Solo si cambia: rehacer el dibujo por un estado nuevo sería trabajo de más.
        if (v.conectado && JSON.stringify(v.aspecto) !== JSON.stringify(servicio.aspecto)) servicio.aspecto = v.aspecto
        if (v.nombre !== "") servicio.nombre = v.nombre
        servicio.vista = v
        if (mas) servicio.nuevoPendiente()
      }
    }
    onExited: function(codigo) {
      servicio.vista = Modelo.vacio()
      servicio.sinInstalar = codigo === 127
      servicio.fallos = Modelo.fallosTras(servicio.fallos, Date.now() - servicio.nacido)
      otraVez.interval = Modelo.espera(servicio.fallos, codigo)
      otraVez.start()
    }
  }

  Timer {
    id: otraVez
    onTriggered: vigia.running = true
  }

  // Con un `omabot` anterior a --sin-esperar, la orden no acaba hasta que Coordi contesta: se da
  // por entregado al salir.
  Component {
    id: envio

    Process {
      id: proceso
      property string texto: ""
      property bool sinEsperar: false
      property double desde: 0
      property bool caducado: false
      // Por si `omabot` se quedara colgado: que «Enviando…» no dure para siempre.
      property Timer limite: Timer {
        interval: Modelo.MAX_ENVIANDO
        running: proceso.sinEsperar && proceso.running
        onTriggered: {
          proceso.caducado = true
          proceso.signal(9)
        }
      }
      command: servicio.orden.concat(sinEsperar ? ["say", "--sin-esperar"] : ["say"])
      environment: servicio.entorno
      stdinEnabled: true
      onStarted: {
        desde = Date.now()
        write(texto)
        stdinEnabled = false
        if (!sinEsperar) servicio.entregado()
      }
      onExited: function(codigo) {
        servicio.envios = servicio.envios.filter(function(p) { return p !== proceso })
        var que = caducado ? "incierto" : Modelo.resultado(codigo, sinEsperar, Date.now() - desde)
        if (que !== "entregado") servicio.noEntregado(que, texto)
        else if (sinEsperar) servicio.entregado()
        proceso.destroy()
      }
    }
  }
}
