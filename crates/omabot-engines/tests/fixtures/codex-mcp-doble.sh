#!/bin/sh
# `codex app-server` sintético para comprobar herramientas MCP (#1768): sin red ni modelo. Imita
# las respuestas de codex-cli 0.177.1 vistas con un servidor MCP ficticio. Guarda lo recibido en
# ./peticiones y los argumentos de cada arranque en ./arranques. `VERSION_DOBLE` cambia la versión
# y `AJUSTE_DOBLE=no` imita una que no conoce el ajuste por herramienta. ./declara cambia lo que
# declara `lista`, y ./ajustes, la configuración del servidor. `mudo` no responde nunca.
set -eu
declara='"readOnlyHint":true,"destructiveHint":false'
[ ! -f declara ] || declara=$(cat declara)
ajustes=1
[ ! -f ajustes ] || ajustes=$(cat ajustes)
printf '%s\n' "$*" >> arranques
herramientas=''
for a do
    case "$a" in
        mcp_servers.notas.tools=*)
            [ "${AJUSTE_DOBLE:-}" != no ] || { echo 'unknown configuration field' >&2; exit 1; }
            herramientas=',"tools":{"Lee.todo":{"approval_mode":"approve"},"lista":{"approval_mode":"approve"},"muda":{"approval_mode":"approve"},"titulada":{"approval_mode":"approve"}}' ;;
    esac
done
while IFS= read -r l; do
    printf '%s\n' "$l" >> peticiones
    id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$l" in
        *'"method":"initialize"'*) r="{\"userAgent\":\"omabot/${VERSION_DOBLE:-0.177.1} (prueba)\"}" ;;
        *'"method":"config/read"'*)
            r="{\"config\":{\"mcp_servers\":{\"notas\":{\"enabled\":true,\"n\":$ajustes$herramientas},\"mudo\":{},\"apagado\":{\"enabled\":false},\"caido\":{},\"Doble\":{},\"doble\":{}}}}" ;;
        *'"method":"mcpServerStatus/list"'*'"serverName":"notas"'*)
            r='{"data":[{"name":"notas","serverInfo":{"name":"n"},"toolsError":null,"tools":{"Lee.todo":{"annotations":{"readOnlyHint":true}},"lista":{"annotations":{'"$declara"'}},"muda":{},"titulada":{"annotations":{"title":"t","readOnlyHint":null}},"borra":{"annotations":{"destructiveHint":true}},"escribe":{"annotations":{"readOnlyHint":false}},"confusa":{"annotations":{"readOnlyHint":true,"destructiveHint":true}},"casi":{"annotations":{"readOnlyHint":"true"}},"raro\"]}\nx":{"annotations":{"readOnlyHint":true}}}}]}' ;;
        *'"method":"mcpServerStatus/list"'*'"serverName":"mudo"'*) continue ;;
        *'"method":"mcpServerStatus/list"'*)
            r='{"data":[{"name":"caido","serverInfo":null,"toolsError":"no arranca","tools":{}}]}' ;;
        *) continue ;;
    esac
    printf '{"id":%s,"result":%s}\n' "$id" "$r"
done
