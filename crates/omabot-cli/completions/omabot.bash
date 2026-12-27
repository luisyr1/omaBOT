# Autocompletado básico para Bash.
# Carga: source /ruta/a/omabot.bash (o instala en /etc/bash_completion.d/).
_omabot_completions() {
    local cur prev words commands subcommands subcommand_index
    cur=${COMP_WORDS[COMP_CWORD]}
    prev=${COMP_WORDS[COMP_CWORD-1]}
    commands='status actualizar modelos config doctor bugreport revisar-contactos informe-campana informe-facturas informe-ventas-netas informe-busquedas bots bot permisos run team plantillas say enviar cola queue watch buscar search tasks objetivo goal dispatches audit paginas recibos puntos notas merge worktrees disco disk procesos processes bandeja inbox questions answer decidir cancel nueva new-chat parar stop retomar resume aparte btw reanudar front proposals accept reject history revert logs service uninstall rutinas ronda sugerencias borradores memoria memory skills boveda bóveda secretos api webhooks web pasarela pasarelas parte terminal rapido rápido abrir open uso usage inyeccion inyección respaldo merge help --help --version'
    if [[ ${COMP_CWORD} -eq 1 ]]; then
        COMPREPLY=( $(compgen -W "$commands" -- "$cur") )
        return
    fi
    case ${COMP_WORDS[1]} in
        config) subcommands='path show' ;;
        bots) subcommands='create' ;;
        bot) subcommands='borrar' ;;
        team) subcommands='apply' ;;
        cola|queue) subcommands='editar ya quitar vaciar' ;;
        objetivo|goal) subcommands='iniciar'; subcommand_index=3 ;;
        worktrees) subcommands='prune' ;;
        disco|disk) subcommands='liberar umbral' ;;
        procesos|processes) subcommands='parar' ;;
        bandeja|inbox) subcommands='leido posponer' ;;
        paginas) subcommands='listar leer' ;;
        recibos) subcommands='verificar exportar' ;;
        puntos) subcommands='deshacer último'; subcommand_index=3 ;;
        notas) subcommands='diff nueva borrar enviar'; subcommand_index=3 ;;
        service) subcommands='install renovar enable status uninstall' ;;
        rutinas) subcommands='crear activar desactivar borrar ejecutar historial propuestas aceptar rechazar' ;;
        ronda) subcommands='config' ;;
        sugerencias) subcommands='ver aceptar descartar' ;;
        borradores) subcommands='enviar descartar' ;;
        memoria|memory) subcommands='ordenar deshacer fijar' ;;
        skills) subcommands='ensenar ver nueva importar borrar activar desactivar' ;;
        boveda|bóveda) subcommands='listar guardar borrar conceder revocar' ;;
        secretos) subcommands='pendientes dar forja motor revocar' ;;
        api) subcommands='estado activar desactivar token' ;;
        webhooks) subcommands='estado complementos activar desactivar' ;;
        pasarela|pasarelas) subcommands='telegram slack discord estado configurar emparejar desemparejar parte quitar' ;;
        parte) subcommands='config' ;;
        uso|usage) subcommands='limite' ;;
        *) subcommands='' ;;
    esac
    if [[ $cur == -* ]]; then
        COMPREPLY=( $(compgen -W '--help -h --json' -- "$cur") )
    elif [[ -n $subcommands && ${COMP_CWORD} -eq ${subcommand_index:-2} ]]; then
        COMPREPLY=( $(compgen -W "$subcommands" -- "$cur") )
    fi
}
complete -F _omabot_completions omabot
