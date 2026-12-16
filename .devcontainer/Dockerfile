# Ubuntu 24.04 LTS ofrece WebKitGTK 4.1/GTK3 y bibliotecas de Tauri 2 en su repositorio.
FROM ubuntu:24.04

COPY scripts/setup-dev.sh /tmp/setup-dev.sh
RUN DEBIAN_FRONTEND=noninteractive bash /tmp/setup-dev.sh --solo-sistema \
    && rm -rf /var/lib/apt/lists/* \
    && if id ubuntu >/dev/null 2>&1; then \
         usermod --login omabot --home /home/omabot --move-home --shell /bin/bash ubuntu; \
       else \
         useradd --create-home --uid 1000 --shell /bin/bash omabot; \
       fi \
    && install -d -o omabot -g "$(id -gn omabot)" /workspaces/omabot

USER omabot
ENV HOME=/home/omabot \
    CARGO_HOME=/home/omabot/.local/share/omabot-dev/cargo \
    RUSTUP_HOME=/home/omabot/.local/share/omabot-dev/rustup \
    PATH=/home/omabot/.local/share/omabot-dev/node/bin:/home/omabot/.local/share/omabot-dev/bin:/home/omabot/.local/share/omabot-dev/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    OMABOT_ENGINE=fake \
    OMABOT_SECRETS=memory
RUN bash /tmp/setup-dev.sh --sin-sistema
WORKDIR /workspaces/omabot
