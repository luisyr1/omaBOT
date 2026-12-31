#!/bin/sh
# `codex app-server` sintético para las pruebas: solo stdio y trazas construidas a mano a partir
# del esquema JSON del protocolo, nunca un Codex real ni la red. Lee un mensaje JSON-RPC por
# línea, guarda todo lo recibido en ./peticiones y decide por el texto del prompt.
set -eu

if [ "${OMABOT_TEST_DUMP_ENV:-}" = 1 ]; then
    /usr/bin/env -0 > entorno
    /bin/pwd -P > directorio
fi

t=sesion-sintetica
u=turno-1

leer() {
    IFS= read -r l || exit 0
    printf '%s\n' "$l" >> peticiones
}
id_de() { printf '%s' "$1" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'; }
responder() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
avisar() { printf '{"jsonrpc":"2.0","method":"%s","params":%s}\n' "$1" "$2"; }
trozo() {
    avisar item/agentMessage/delta \
        "{\"threadId\":\"$t\",\"turnId\":\"$u\",\"itemId\":\"${2:-m1}\",\"delta\":\"$1\"}"
}
elemento() { avisar "item/$1" "{\"threadId\":\"$t\",\"turnId\":\"$u\",\"item\":$2}"; }
fin() {
    avisar turn/completed \
        "{\"threadId\":\"$t\",\"turn\":{\"id\":\"$u\",\"items\":[],\"status\":\"$1\"${2:+,\"error\":$2}}}"
}
uso() {
    avisar thread/tokenUsage/updated \
        "{\"threadId\":\"$t\",\"turnId\":\"${3:-$u}\",\"tokenUsage\":{\"total\":$1,\"last\":$2,\"modelContextWindow\":200000}}"
}
uso_anticipado() {
    uso '{"inputTokens":1500,"cachedInputTokens":600,"outputTokens":150,"totalTokens":1650}' \
        '{"inputTokens":500,"cachedInputTokens":200,"outputTokens":50,"totalTokens":550}' "${1:-$u}"
}
# Abre el hilo con el sandbox pedido (o el de $CODEX_DOBLE_SANDBOX, para fingir una
# configuración que lo ignora) y las aprobaciones al cliente.
hilo() {
    case "${CODEX_DOBLE_SANDBOX:-$l}" in
        *'"sandbox":"read-only"'* | readOnly) sb=readOnly ;;
        *) sb=workspaceWrite ;;
    esac
    responder "$1" "{\"thread\":{\"id\":\"$t\"},\"model\":\"modelo-sintetico\",\"approvalsReviewer\":\"${CODEX_DOBLE_REVISOR:-user}\",\"sandbox\":{\"type\":\"$sb\"}}"
}
# Decisión de la última respuesta a una aprobación, a ./decision.
decision() {
    leer
    printf '%s\n' "$l" | sed -n 's/.*"decision":"\([a-zA-Z]*\)".*/\1/p' >> decision
}

leer
case "$l" in *'"method":"initialize"'*) ;; *) exit 90 ;; esac
responder "$(id_de "$l")" \
    '{"codexHome":"/nada","platformFamily":"unix","platformOs":"linux","userAgent":"doble"}'
leer
case "$l" in *'"method":"initialized"'*) ;; *) exit 91 ;; esac

leer
case "$l" in
    *'"method":"thread/resume"'*)
        case "$l" in
            *"\"threadId\":\"$t\""*) hilo "$(id_de "$l")" ;;
            *)
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32600,"message":"no existe"}}\n' \
                    "$(id_de "$l")"
                leer
                case "$l" in *'"method":"thread/start"'*) ;; *) exit 92 ;; esac
                hilo "$(id_de "$l")" ;;
        esac ;;
    *'"method":"thread/start"'*) hilo "$(id_de "$l")" ;;
    *) exit 93 ;;
esac

leer
case "$l" in *'"method":"turn/start"'*) ;; *) exit 94 ;; esac
case "$l" in
    *'"text":"uso-fallido"'* | *'"text":"uso-interrumpido"'*)
        uso_anticipado otro-turno
        uso_anticipado ;;
    *)
        avisar turn/started "{\"threadId\":\"$t\",\"turn\":{\"id\":\"$u\",\"items\":[],\"status\":\"inProgress\"}}" ;;
esac
responder "$(id_de "$l")" "{\"turn\":{\"id\":\"$u\",\"items\":[],\"status\":\"inProgress\"}}"

case "$l" in
    *'"text":"normal"'*)
        trozo Hola
        fin completed ;;
    *'"text":"duplicado"'*)
        trozo Hola
        fin completed
        fin completed ;;
    *'"text":"reanudar"'*)
        trozo Seguimos
        fin completed ;;
    *'"text":"error"'*)
        fin failed '{"message":"fallo sintético"}' ;;
    *'"text":"malformada"'*)
        printf '{"jsonrpc":"2.0",\n' ;;
    *'"text":"limite"'*)
        e='{"message":"You have hit your usage limit. Try again in 2 hours.","codexErrorInfo":"usageLimitExceeded"}'
        avisar error "{\"threadId\":\"$t\",\"turnId\":\"$u\",\"willRetry\":false,\"error\":$e}"
        fin failed "$e" ;;
    *'"text":"cancelar"'*)
        printf '%s\n' "$$" > pid
        uso_anticipado
        trozo Midiendo
        leer
        case "$l" in *'"method":"turn/interrupt"'*"\"turnId\":\"$u\""*) : > interrumpido ;; esac
        fin interrupted
        while leer; do :; done ;;
    *'"text":"mensajes"'*)
        trozo Uno m1
        elemento completed '{"type":"agentMessage","id":"m1","text":"Uno"}'
        elemento completed '{"type":"agentMessage","id":"m2","text":"Dos"}'
        fin completed ;;
    *'"text":"orden"'*)
        elemento started '{"type":"commandExecution","id":"c1","command":"cargo test","commandActions":[],"cwd":"/","status":"inProgress"}'
        printf '{"jsonrpc":"2.0","id":"a1","method":"item/commandExecution/requestApproval","params":{"threadId":"%s","turnId":"%s","itemId":"c1","startedAtMs":0,"command":"cargo test"}}\n' "$t" "$u"
        decision
        elemento completed '{"type":"commandExecution","id":"c1","command":"cargo test","commandActions":[],"cwd":"/","status":"completed","exitCode":0,"aggregatedOutput":"ok\n"}'
        trozo Hecho
        fin completed ;;
    *'"text":"parche"'*)
        elemento started '{"type":"fileChange","id":"f1","status":"inProgress","changes":[{"path":"src/a.rs","kind":{"type":"update"},"diff":""},{"path":"/otra/b.rs","kind":{"type":"add"},"diff":""}]}'
        printf '{"jsonrpc":"2.0","id":7,"method":"item/fileChange/requestApproval","params":{"threadId":"%s","turnId":"%s","itemId":"f1","startedAtMs":0}}\n' "$t" "$u"
        decision
        trozo Hecho
        fin completed ;;
    *'"text":"protegido"'*)
        elemento started '{"type":"fileChange","id":"f2","status":"inProgress","changes":[{"path":".gitea/workflows/x.yml","kind":{"type":"update"},"diff":""},{"path":"AGENTS.md","kind":{"type":"update"},"diff":""}]}'
        printf '{"jsonrpc":"2.0","id":11,"method":"item/fileChange/requestApproval","params":{"threadId":"%s","turnId":"%s","itemId":"f2","startedAtMs":0}}\n' "$t" "$u"
        decision
        trozo Hecho
        fin completed ;;
    *'"text":"extras"'*)
        printf '{"jsonrpc":"2.0","id":8,"method":"item/permissions/requestApproval","params":{"threadId":"%s","turnId":"%s","itemId":"p1"}}\n' "$t" "$u"
        leer
        printf '{"jsonrpc":"2.0","id":9,"method":"mcpServer/elicitation/request","params":{"threadId":"%s"}}\n' "$t"
        leer
        printf '{"jsonrpc":"2.0","id":10,"method":"algo/nuevo","params":{}}\n'
        leer
        trozo Hecho
        fin completed ;;
    *'"text":"mcp-'*)
        # Aprobación de una herramienta MCP como la manda codex-cli 0.177.1 (#1768).
        srv=notas; dice=lee; hilo=$t; turno=$u; modo=form; pide='{}'; clase=mcp_tool_call
        veces=1; anuncia=lee; parametros='{"q":"x"}'
        case "$l" in
            *'"mcp-otra"'*) dice=escribe ;;
            *'"mcp-parametros"'*) parametros='{"q":"y"}' ;;
            *'"mcp-hilo"'*) hilo=otro ;;
            *'"mcp-turno"'*) turno=otro ;;
            *'"mcp-url"'*) modo=url ;;
            *'"mcp-formulario"'*) pide='{"clave":{"type":"string"}}' ;;
            *'"mcp-clase"'*) clase=otra ;;
            *'"mcp-dos"'*) veces=2 ;;
            *'"mcp-raro"'*) dice='lee\ntodo'; anuncia=$dice ;;
        esac
        item="{\"type\":\"mcpToolCall\",\"id\":\"h1\",\"server\":\"notas\",\"tool\":\"$anuncia\",\"arguments\":{\"q\":\"x\"}"
        elemento started "$item,\"status\":\"inProgress\"}"
        while [ "$veces" -gt 0 ]; do
            printf '{"id":%s,"method":"mcpServer/elicitation/request","params":{"threadId":"%s","turnId":"%s","serverName":"%s","mode":"%s","_meta":{"codex_approval_kind":"%s","persist":["session","always"],"tool_name":"%s","tool_params":%s},"message":"m","requestedSchema":{"type":"object","properties":%s}}}\n' \
                "$((20 + veces))" "$hilo" "$turno" "$srv" "$modo" "$clase" "$dice" "$parametros" "$pide"
            leer
            printf '%s\n' "$l" | sed -n 's/.*"action":"\([a-z]*\)".*/\1/p' >> decision
            veces=$((veces - 1))
        done
        elemento completed "$item,\"status\":\"completed\"}"
        trozo Hecho
        fin completed ;;
    *'"text":"dirigir"'*)
        trozo Leyendo
        leer
        case "$l" in
            *'"method":"turn/steer"'*"\"expectedTurnId\":\"$u\""*)
                responder "$(id_de "$l")" "{\"turnId\":\"$u\"}"
                trozo " visto" ;;
            *) exit 95 ;;
        esac
        fin completed ;;
    *'"text":"uso-fallido"'* | *'"text":"uso-interrumpido"'*)
        uso '{"inputTokens":"1500"}' \
            '{"inputTokens":500,"cachedInputTokens":200,"outputTokens":50,"totalTokens":550}'
        uso '{"inputTokens":2200,"cachedInputTokens":900,"outputTokens":180,"totalTokens":2380}' \
            '{"inputTokens":700,"cachedInputTokens":300,"outputTokens":30,"totalTokens":730}'
        case "$l" in
            *'"text":"uso-fallido"'*) fin failed '{"message":"fallo sintético"}' ;;
            *) fin interrupted ;;
        esac ;;
    *'"text":"uso"'*)
        # Antes del turno, el hilo ya llevaba 1000 de entrada (400 de caché) y 100 de salida.
        uso '{"inputTokens":1500,"cachedInputTokens":600,"outputTokens":150,"reasoningOutputTokens":0,"totalTokens":1650}' \
            '{"inputTokens":500,"cachedInputTokens":200,"outputTokens":50,"reasoningOutputTokens":0,"totalTokens":550}'
        uso '{"inputTokens":1500,"cachedInputTokens":600,"outputTokens":150,"reasoningOutputTokens":0,"totalTokens":1650}' \
            '{"inputTokens":500,"cachedInputTokens":200,"outputTokens":50,"reasoningOutputTokens":0,"totalTokens":550}'
        uso '{"inputTokens":2200,"cachedInputTokens":900,"outputTokens":180,"reasoningOutputTokens":0,"totalTokens":2380}' \
            '{"inputTokens":700,"cachedInputTokens":300,"outputTokens":30,"reasoningOutputTokens":0,"totalTokens":730}'
        trozo Hola
        fin completed ;;
    *) exit 96 ;;
esac
# Cierre limpio: sale al cerrarse la entrada.
while leer; do :; done
