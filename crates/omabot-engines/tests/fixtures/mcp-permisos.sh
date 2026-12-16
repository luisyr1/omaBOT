#!/bin/sh
# Servidor MCP sintético con la herramienta de permisos: guarda la llamada en $1 y responde
# con la decisión de $2 (`allow`, `deny` u otra de las de abajo), como la `approval_prompt` del daemon.
# Junto a $1, `todas` acumula las llamadas y `retirada` guarda la última petición retirada.
set -eu
read -r peticion
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"doble","version":"0"}}}'
read -r peticion
read -r peticion
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"approval_prompt"}]}}'
read -r peticion
caso=$2
case "$peticion" in
    *'"withdraw":true'*)
        printf '%s\n' "$peticion" > "${1%/*}/retirada"
        caso=deny ;;
    *)
        printf '%s\n' "$peticion" >> "${1%/*}/todas"
        printf '%s\n' "$peticion" > "$1" ;;
esac
case "$caso" in
    allow) decision='{\"behavior\":\"allow\",\"updatedInput\":{}}' ;;
    # Permite, pero con otra orden: en ACP no se puede cambiar.
    cambiar) decision='{\"behavior\":\"allow\",\"updatedInput\":{\"command\":\"otra\"}}' ;;
    ilegible) decision='esto no es JSON' ;;
    # Permite cuando el agente ya ha anulado la petición (deja `anulada`).
    tarde)
        while [ ! -e "${1%/*}/anulada" ]; do /bin/sleep 0.02; done
        decision='{\"behavior\":\"allow\",\"updatedInput\":{}}' ;;
    # Permite, pero mientras se decide cambian el directorio `sub` por un enlace.
    enlazar)
        /bin/mv "${1%/*}/sub" "${1%/*}/antes"
        /bin/ln -s antes "${1%/*}/sub"
        decision='{\"behavior\":\"allow\",\"updatedInput\":{}}' ;;
    # Nadie responde a la pregunta.
    esperar) exec /bin/sleep 30 ;;
    *) decision='{\"behavior\":\"deny\",\"message\":\"no\"}' ;;
esac
printf '{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$decision"
