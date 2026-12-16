#!/bin/sh
# Responde solo con trazas construidas para la suite, nunca con una CLI real.
set -eu

if [ "${OMABOT_TEST_DUMP_ENV:-}" = 1 ]; then
    /usr/bin/env -0 > entorno
    /bin/pwd -P > directorio
fi

motor=${0##*/}
if [ "$motor" = mcp-doble ]; then
    printf '%s\n' "$$" > "$1"
    exec /bin/sleep 30
fi

sesion=sesion-sintetica
reanudada=
fichero=
anterior=
for argumento do
    case "$anterior" in
        --resume|--) reanudada=$argumento ;;
        --prompt-file) fichero=$argumento ;;
    esac
    case "$argumento" in
        --resume=*) reanudada=${argumento#--resume=} ;;
    esac
    anterior=$argumento
done

case "$motor" in
    # Claude recibe el prompt como mensaje `stream-json` en una línea y stdin sigue abierto.
    claude-doble) prompt=$(head -n 1 | sed -n 's/.*"text":"\([^"]*\)".*/\1/p') ;;
    codex-doble) prompt=$(cat) ;;
    grok-doble) prompt=$(cat "$fichero") ;;
    *) exit 92 ;;
esac
case "$prompt" in
    normal|duplicado)
        [ -z "$reanudada" ]
        texto=Hola ;;
    reanudar)
        [ "$reanudada" = "$sesion" ]
        if [ "$motor" = codex-doble ]; then
            [ "$1" = exec ] && [ "$2" = resume ]
        fi
        texto=Seguimos ;;
    error)
        printf '%s\n' 'fallo sintético del proceso' >&2
        exit 23 ;;
    malformada)
        printf '%s\n' 'esto no es JSON' '{'
        exit 0 ;;
    cancelar)
        printf '%s\n' "$$" > pid
        exec /bin/sleep 30 ;;
    limite)
        # Límite de uso de la suscripción, con el texto de cada CLI.
        case "$motor" in
            claude-doble)
                printf '{"type":"system","subtype":"init","session_id":"%s"}\n' "$sesion"
                printf '{"type":"result","subtype":"success","is_error":true,"result":"%s","session_id":"%s"}\n' \
                    'Claude AI usage limit reached|1796403600' "$sesion" ;;
            codex-doble)
                printf '{"type":"error","message":"%s"}\n' \
                    "You've hit your usage limit. Try again in 2 hours 5 minutes." ;;
            grok-doble)
                printf '{"type":"error","message":"%s"}\n' 'Usage limit reached, resets 6pm' ;;
        esac
        exit 1 ;;
    *) exit 91 ;;
esac

case "$motor" in
    claude-doble)
        printf '{"type":"system","subtype":"init","session_id":"%s"}\n' "$sesion"
        printf '{"type":"result","subtype":"success","result":"%s","session_id":"%s"}\n' "$texto" "$sesion"
        final='{"type":"result","subtype":"success","result":"duplicado"}' ;;
    codex-doble)
        printf '{"type":"thread.started","thread_id":"%s"}\n' "$sesion"
        printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n' "$texto"
        final='{"type":"turn.completed"}'
        printf '%s\n' "$final" ;;
    grok-doble)
        printf '{"type":"text","data":"%s"}\n' "$texto"
        final=$(printf '{"type":"end","stopReason":"end_turn","sessionId":"%s"}' "$sesion")
        printf '%s\n' "$final" ;;
esac
if [ "$prompt" = duplicado ]; then
    printf '%s\n' "$final"
fi
