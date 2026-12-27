# Conectar Google Calendar (#1654)

Sirve para ver en omaBOT tu agenda de hoy. Solo se lee: omaBOT no puede crear, cambiar
ni borrar nada. De momento la ves tú en su pantalla. Ningún bot ni ninguna IA la recibe.

Está en **Ajustes → Complementos → Google Calendar**, en Linux y delante del ordenador
donde está omaBOT.

## Conectar

Google pide que cada persona use su propia llave. Allí se llama «cliente de OAuth». Son unos
diez minutos, una sola vez, y es gratis. La pantalla te lleva en siete pasos y dice cuántos
quedan. Puedes ir al navegador, o a otra pantalla de omaBOT, y volver: el paso y lo copiado
siguen ahí hasta que cierres la aplicación.

1. **Antes de empezar.** Lo que podrá hacer omaBOT y lo que no.
2. **Abre Google.** El botón abre la página. Entra con la cuenta que quieres conectar.
3. **Elige el proyecto.** Google guarda cada llave en un proyecto. Si te deja elegir, crea uno
   nuevo. Si no pregunta, lo crea él con el nombre `personal-mode-app`.
4. **Crea tu llave.** Elige **Aplicación de escritorio**, deja sin marcar la casilla del agente
   con IA, acepta las condiciones y pulsa **Continuar**. No cierres esa ventana.
5. **Copia la llave aquí.** Son dos textos: **ID de cliente** y **Secreto**. Google solo
   enseña el secreto una vez. Si cerraste la ventana sin copiarlo, crea otra llave. No los
   pegues en ningún chat.
6. **Enciende el calendario.** Entra con la misma cuenta, elige el proyecto de tu llave y pulsa
   **Habilitar**. Si dudas con el proyecto, omaBOT te dice su número. Google enseña el de cada
   uno en su [página de bienvenida](https://console.cloud.google.com/welcome), debajo del saludo.
7. **Da permiso.** Si el llavero está cerrado, te pide su contraseña. Luego se abre el
   navegador: deja marcadas las casillas y pulsa **Permitir**. Tienes cinco minutos.

Al terminar, omaBOT te dice qué cuenta se ha conectado y te pregunta si es la tuya. Si no la
reconoces, pulsa **No, quitarla**. Hasta que contestes no se lee la agenda, y la pregunta sigue
ahí aunque cierres omaBOT.

### La casilla del agente con IA

Google la llama «Use this client for an AI-powered agent». Marcarla declara que la llave la
usa un agente de IA en tu nombre. No da más permisos. Google pide
[una llave para cada cosa](https://support.google.com/cloud/answer/15549257): una normal para
lo que haces tú y otra solo para agentes.

Hoy ningún bot lee tu agenda, así que esta llave va **sin marcar**. Cuando omaBOT permita que
un bot la lea, hará falta crear otra llave, esa con la casilla marcada. omaBOT te lo dirá
entonces. No te servirá con marcar esta después, porque ya la usas para otra cosa.

## Si algo no va

| Qué ves | Qué hacer |
| --- | --- |
| Falta encender el calendario en Google | Pulsa **Abrir la página de Google**, elige el proyecto de tu llave y pulsa **Habilitar**. Puede tardar un par de minutos. Tu cuenta ya está conectada: basta con volver a intentarlo. |
| Google no reconoce esa llave | Copia otra vez los dos textos y comprueba que la llave es de «Aplicación de escritorio». |
| Esa llave es de otra cuenta | Entra en Google con la cuenta con la que la creaste. Para conectar otra, pulsa **Crear otra llave** y hazlo con esa cuenta. |
| Falta el permiso para el calendario | Vuelve a intentarlo y deja marcadas las casillas. |
| Tu organización no permite esta conexión | Tiene que autorizarla su administrador. |
| Google ha dejado de aceptar el permiso | Pulsa **Volver a conectar**. No hace falta copiar la llave otra vez. Si te pasa cada semana, tu llave es de un proyecto «Externo» en pruebas, y Google [le quita el permiso a los siete días](https://developers.google.com/identity/protocols/oauth2#expiration): crea otra con los pasos de omaBOT. |
| El llavero está bloqueado | Al conectar o desconectar omaBOT te pide abrirlo. Si no aparece la ventana, desbloquéalo en «Contraseñas y claves» y vuelve a intentarlo. |

Algunos errores los enseña Google en su propia página y no vuelve a omaBOT. Los más
corrientes están en **¿Google te enseña un error?**. Para pedir ayuda, **Copiar
diagnóstico** copia el paso y el motivo, y ningún dato tuyo.

## Qué se guarda

| Qué | Dónde |
| --- | --- |
| La llave y el permiso | En el llavero de este ordenador. |
| La dirección de la cuenta, si sigue conectada, si has dicho que es tuya y el número del proyecto | En la base de datos de omaBOT y en sus copias de seguridad. |
| Tus eventos | En ningún sitio. Se piden a Google al abrir la pantalla y se olvidan al salir. |

La agenda usa la hora de este ordenador y los calendarios que tienes marcados en Google
Calendar, con un máximo de 25 calendarios y 50 eventos. No se piden las descripciones ni
quiénes son los invitados, solo cuántos.

## Desconectar

**Desconectar** pide a Google que retire el permiso y borra la llave, el permiso y la cuenta
de este ordenador. Sin internet borra lo de aquí y te dice que quites el acceso en
[tu cuenta de Google](https://myaccount.google.com/connections).
