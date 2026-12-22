#!/bin/sh
# Agente ACP sintético para las pruebas: solo stdio y trazas construidas a mano, nunca un
# agente real. Lee una petición por línea (JSON compacto de omaBOT) y decide por el texto
# del prompt. Argumentos: variante de `initialize` y, opcional, `registrar`.
set -eu

if [ "${OMABOT_TEST_DUMP_ENV:-}" = 1 ]; then
    /usr/bin/env -0 > entorno
    /bin/pwd -P > directorio
fi

s=sesion-sintetica
responder() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
actualizar() {
    printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":%s}}\n' "$s" "$1"
}
trozo() {
    actualizar "{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"$1\"}}"
}
fin() { responder 4 "{\"stopReason\":\"$1\"}"; }
llamada='{"toolCallId":"t1","title":"git status","kind":"execute","rawInput":{"command":"git status"}}'
no='{"optionId":"no","name":"No","kind":"reject_once"}'
si='{"optionId":"si","name":"Sí","kind":"allow_once"}'
siempre='{"optionId":"siempre","name":"Siempre","kind":"allow_always"}'
# Petición de permiso: sesión, llamada y opciones.
pedir() {
    printf '{"jsonrpc":"2.0","id":"permiso","method":"session/request_permission","params":{"sessionId":"%s","toolCall":%s,"options":%s}}\n' "$1" "$2" "$3"
}
# Lee la respuesta a `pedir` y acaba el turno según lo que se eligió.
resolver() {
    read -r respuesta
    case "$respuesta" in *'"id":"permiso"'*) ;; *) exit 80 ;; esac
    case "$respuesta" in
        *'"optionId":"si"'*) trozo permitido; fin end_turn ;;
        *'"optionId":"no"'*) trozo denegado; fin end_turn ;;
        *'"outcome":"cancelled"'*)
            trozo 'denegado con motivo'
            fin end_turn ;;
        *) exit 78 ;;
    esac
}

# Lee la respuesta a una petición retirada (siempre `cancelled`) y acaba el turno.
retirada() {
    read -r respuesta
    case "$respuesta" in *'"id":"permiso"'*) ;; *) exit 77 ;; esac
    case "$respuesta" in *'"outcome":"cancelled"'*) ;; *) exit 76 ;; esac
    trozo retirada
    fin end_turn
}
# Espera a que el puente sintético haya recibido la pregunta.
preguntada() {
    while [ ! -s llamada ]; do /bin/sleep 0.02; done
}

# El agente no hereda el entorno del daemon.
[ -z "${ACP_DOBLE_NO_HEREDAR+x}" ] || exit 89

read -r peticion
case "$peticion" in *'"method":"initialize"'*'"protocolVersion":1'*) ;; *) exit 90 ;; esac
case "${1:-}" in
    version) responder 1 '{"protocolVersion":9}'; exit 0 ;;
    sin-carga) responder 1 '{"protocolVersion":1,"agentCapabilities":{}}' ;;
    *) responder 1 '{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}' ;;
esac

reanudada=
read -r peticion
case "$peticion" in
    *'"method":"session/load"'*)
        case "$peticion" in *"\"sessionId\":\"$s\""*) ;; *) exit 88 ;; esac
        # La historia repetida al cargar no es parte del turno.
        trozo historia
        responder 2 null
        reanudada=1 ;;
    *'"method":"session/new"'*)
        # Con `registrar`, se guarda la petición para comprobar los servidores MCP.
        if [ "${2:-}" = registrar ]; then
            printf '%s\n' "$peticion" > mcp-recibido
        fi
        responder 3 "{\"sessionId\":\"$s\"}" ;;
    *) exit 87 ;;
esac

read -r peticion
# Elegir el modelo de la ficha (opción `model` de la sesión): se guarda el elegido; uno que
# el agente no tiene se rechaza.
case "$peticion" in
    *'"method":"session/set_config_option"'*)
        case "$peticion" in *'"configId":"model"'*) ;; *) exit 85 ;; esac
        case "$peticion" in
            *'"value":"proveedor/inexistente"'*)
                printf '{"jsonrpc":"2.0","id":5,"error":{"code":-32602,"message":"modelo desconocido"}}\n'
                read -r peticion || exit 0
                exit 84 ;;
        esac
        printf '%s\n' "$peticion" > modelo-elegido
        responder 5 '{"configOptions":[]}'
        read -r peticion ;;
esac
case "$peticion" in *'"method":"session/prompt"'*) ;; *) exit 86 ;; esac
case "$peticion" in
    *'normal","type":"text"'* | *'duplicado","type":"text"'*)
        [ -z "$reanudada" ]
        trozo Hola
        fin end_turn
        case "$peticion" in *'duplicado","type"'*) fin end_turn ;; esac ;;
    *'reanudar","type":"text"'*)
        [ -n "$reanudada" ]
        trozo Seguimos
        fin end_turn ;;
    *'error","type":"text"'*)
        printf '%s\n' 'fallo sintético del proceso' >&2
        exit 23 ;;
    *'malformada","type":"text"'*)
        printf '%s\n' 'esto no es JSON'
        exit 0 ;;
    *'cancelar","type":"text"'*)
        printf '%s\n' "$$" > pid
        exec /bin/sleep 30 ;;
    *'limite","type":"text"'*)
        printf '{"jsonrpc":"2.0","id":4,"error":{"code":-32000,"message":"%s"}}\n' \
            "You've hit your usage limit. Try again in 2 hours."
        exit 0 ;;
    # El proceso se cae a mitad del turno o con un permiso pendiente.
    *'caida","type":"text"'*)
        trozo Uno
        printf '%s\n' 'caída sintética del proceso' >&2
        exit 23 ;;
    *'permiso-abandonado","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        printf '%s\n' 'caída sintética del proceso' >&2
        exit 23 ;;
    # Mensajes que no cumplen JSON-RPC.
    *'rpc-version","type":"text"'*)
        printf '%s\n' '{"jsonrpc":"1.0","id":4,"result":{"stopReason":"end_turn"}}' ;;
    *'rpc-lista","type":"text"'*)
        printf '%s\n' '[{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}]' ;;
    *'rpc-id","type":"text"'*) responder 99 '{"stopReason":"end_turn"}' ;;
    *'rpc-peticion","type":"text"'*)
        printf '%s\n' '{"jsonrpc":"2.0","id":{},"method":"session/request_permission","params":{}}' ;;
    *'rpc-vacia","type":"text"'*) printf '%s\n' '{"jsonrpc":"2.0","id":4}' ;;
    *'rpc-motivo","type":"text"'*) fin inventado ;;
    *'rpc-enorme","type":"text"'*) exec /usr/bin/head -c 1200000 /dev/zero ;;
    # Permisos raros.
    *'sin-permitir","type":"text"'*) pedir "$s" "$llamada" "[$no,$siempre]"; resolver ;;
    *'repetidas","type":"text"'*)
        pedir "$s" "$llamada" "[$si,{\"optionId\":\"si\",\"kind\":\"reject_once\"},$no]"
        resolver ;;
    *'sin-llamada","type":"text"'*)
        pedir "$s" '{"title":"git status","kind":"execute"}' "[$no,$si]"
        resolver ;;
    *'sin-orden","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","title":"git status","kind":"execute","rawInput":{"script":"otra"}}' "[$no,$si]"
        resolver ;;
    *'otra-sesion","type":"text"'*) pedir ajena "$llamada" "[$no,$si]"; resolver ;;
    *'sin-lista","type":"text"'*) pedir "$s" "$llamada" '"si"'; resolver ;;
    *'sin-rechazo","type":"text"'*)
        pedir "$s" "$llamada" "[$siempre]"
        read -r respuesta
        case "$respuesta" in *'"outcome":"cancelled"'*) ;; *) exit 78 ;; esac
        trozo 'denegado con motivo'
        fin end_turn ;;
    # La orden solo en el título, o en un campo que no se conoce: no se pregunta.
    *'solo-titulo","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","title":"git status","kind":"execute"}' "[$no,$si]"
        resolver
        case "$respuesta" in *'"reason":"omaBOT lo deniega sin preguntar: '*) ;; *) exit 75 ;; esac ;;
    *'campo-nuevo","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","kind":"execute","rawInput":{"command":"ls","shell":"otra"}}' "[$no,$si]"
        resolver ;;
    # La petición solo nombra una llamada que ya se contó entera.
    *'ya-contada","type":"text"'*)
        actualizar '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"git status","kind":"execute","status":"pending","rawInput":{"command":"git status"}}'
        pedir "$s" '{"toolCallId":"t1"}' "[$no,$si]"
        resolver ;;
    # El fichero solo en las ubicaciones, o el cambio solo en el `diff`: no se pregunta.
    *'solo-ubicacion","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","kind":"delete","locations":[{"path":"a"}]}' "[$no,$si]"
        resolver ;;
    *'solo-diff","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","kind":"edit","rawInput":{"path":"sub/x"},"content":[{"type":"diff","path":"sub/x","newText":"n"}]}' "[$no,$si]"
        resolver ;;
    *'orden-en-lista","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","kind":"execute","rawInput":{"command":["git","status"]}}' "[$no,$si]"
        resolver ;;
    *'editar","type":"text"'*)
        /bin/mkdir -p sub
        pedir "$s" '{"toolCallId":"t1","title":"Retoque","kind":"edit","rawInput":{"path":"sub/x","oldText":"antes","newText":"después"}}' "[$no,$si]"
        resolver ;;
    # La petición se anula antes de que el puente la permita (espera a `anulada`): entera, o a
    # medias y el resto más tarde.
    *'carrera-entera","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        preguntada
        printf '%s\n' '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"permiso"}}'
        : > anulada
        retirada ;;
    *'carrera-a-medias","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        preguntada
        printf '%s' '{"jsonrpc":"2.0","method":"$/cancel_request",'
        : > anulada
        /bin/sleep 0.5
        printf '%s\n' '"params":{"requestId":"permiso"}}'
        retirada ;;
    # Actividad con un marcador que cruza los topes de otros motores (300 caracteres y 8 KiB).
    *'actividad-larga","type":"text"'*)
        marcador=MARCADOR-FICTICIO-QUE-CRUZA-EL-CORTE
        relleno=$(printf '%0285d' 0)
        actualizar "{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"t1\",\"title\":\"x\",\"kind\":\"execute\",\"rawInput\":{\"command\":\"$relleno $marcador\"}}"
        relleno=$(printf '%08180d' 0)
        actualizar "{\"sessionUpdate\":\"tool_call_update\",\"toolCallId\":\"t1\",\"status\":\"completed\",\"content\":[{\"type\":\"content\",\"content\":{\"type\":\"text\",\"text\":\"$relleno $marcador\"}}]}"
        trozo hecho
        fin end_turn ;;
    # La petición deja de valer mientras se pregunta.
    *'retirar-anular","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        preguntada
        printf '%s\n' '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"permiso"}}'
        retirada ;;
    # Con el daemon: retira la petición cuando aparece el fichero del tercer argumento.
    *'\nretirar-aviso\n\n[omaBOT'*)
        pedir "$s" "$llamada" "[$no,$si]"
        while [ ! -e "$3" ]; do /bin/sleep 0.02; done
        printf '%s\n' '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"permiso"}}'
        retirada ;;
    *'retirar-avanzar","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        preguntada
        actualizar '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"in_progress"}'
        retirada ;;
    *'retirar-cambiar","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        preguntada
        actualizar '{"sessionUpdate":"tool_call_update","toolCallId":"t1","rawInput":{"command":"otra"}}'
        retirada ;;
    # La misma petición otra vez: con otro identificador se pregunta de nuevo; con el mismo, no
    # se sabe a cuál se responde.
    *'pedir-otra-vez","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        read -r respuesta
        case "$respuesta" in *'"optionId":"si"'*) ;; *) exit 74 ;; esac
        pedir "$s" "$llamada" "[$no,$si]" | /bin/sed 's/"id":"permiso"/"id":"permiso-2"/'
        read -r respuesta
        case "$respuesta" in *'"id":"permiso-2"'*) ;; *) exit 73 ;; esac
        case "$respuesta" in *'"optionId":"si"'*) ;; *) exit 72 ;; esac
        trozo 'dos veces'
        fin end_turn ;;
    *'mismo-identificador","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        read -r respuesta
        pedir "$s" "$llamada" "[$no,$si]"
        /bin/cat > /dev/null ;;
    # Claves repetidas, a cualquier profundidad.
    *'rpc-repetida","type":"text"'*)
        pedir "$s" '{"toolCallId":"t1","kind":"execute","rawInput":{"command":"ls","command":"otra"}}' "[$no,$si]"
        /bin/cat > /dev/null ;;
    # Un fallo con una credencial y una ruta (ficticias) en el mensaje y en la salida de error.
    *'fallo-indiscreto","type":"text"'*)
        printf '%s\n' "clave sk-ficticia-0000 en /ruta/ficticia/agente.toml" >&2
        printf '{"jsonrpc":"2.0","id":4,"error":{"code":-32000,"message":"%s","data":{"ruta":"%s"}}}\n' \
            "Invalid API key: sk-ficticia-0000" /ruta/ficticia/agente.toml
        exit 0 ;;
    # Sigue hablando mientras espera la decisión.
    *'adelantado","type":"text"'*)
        pedir "$s" "$llamada" "[$no,$si]"
        trozo 'Antes '
        resolver ;;
    # Desde el daemon, el texto acaba con el reloj del turno (#337).
    *'permiso","type":"text"'* | *'\npermiso\n\n[omaBOT'*)
        trozo Uno
        actualizar '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"git status","kind":"execute","status":"pending","rawInput":{"command":"git status"}}'
        # Lo que omaBOT no ofrece se responde con «método no encontrado».
        printf '{"jsonrpc":"2.0","id":"archivo","method":"fs/read_text_file","params":{"sessionId":"%s","path":"/sin-acceso"}}\n' "$s"
        read -r respuesta
        case "$respuesta" in *'"id":"archivo"'*) ;; *) exit 85 ;; esac
        case "$respuesta" in *'-32601'*) ;; *) exit 84 ;; esac
        printf '{"jsonrpc":"2.0","id":"permiso","method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"t1","title":"git status","kind":"execute","rawInput":{"command":"git status"}},"options":[{"optionId":"no","name":"No","kind":"reject_once"},{"optionId":"si","name":"Sí","kind":"allow_once"},{"optionId":"siempre","name":"Siempre","kind":"allow_always"}]}}\n' "$s"
        read -r respuesta
        case "$respuesta" in *'"id":"permiso"'*) ;; *) exit 83 ;; esac
        case "$respuesta" in
            *'"optionId":"si"'*)
                actualizar '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"limpio"}}]}'
                trozo ' permitido'
                fin end_turn ;;
            *'"optionId":"no"'*)
                actualizar '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"failed"}'
                trozo ' denegado'
                fin end_turn ;;
            *'"outcome":"cancelled"'*)
                read -r cancelacion
                case "$cancelacion" in *'"method":"session/cancel"'*) ;; *) exit 82 ;; esac
                printf '%s\n' ok > cancelacion-confirmada
                fin cancelled ;;
            *) exit 81 ;;
        esac ;;
    *) exit 91 ;;
esac
