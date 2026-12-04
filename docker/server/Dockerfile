FROM archlinux:latest

RUN printf 'Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch\n' > /etc/pacman.d/mirrorlist \
    && pacman -Sy --disable-download-timeout --noconfirm --needed \
        qemu-img \
        xfsprogs \
        e2fsprogs \
        nfs-utils \
        samba \
        util-linux \
        kmod \
        python \
    && pacman -Scc --noconfirm

WORKDIR /opt/fpt
ARG CACHEBUST=0
COPY target/release/fptserver /opt/fpt/fptserver
COPY target/release/fpt-agent /opt/fpt/fpt-agent
COPY target/release/fpt-fsm /opt/fpt/fpt-fsm
COPY target/release/fpt-manager /opt/fpt/fpt-manager
COPY docker/server/entrypoint.sh /opt/fpt/entrypoint.sh
COPY docker/server/fsm_smoke.py /opt/fpt/fsm_smoke.py
COPY docker/server/nfs_smoke.py /opt/fpt/nfs_smoke.py
COPY docker/server/nfs_export_smoke.sh /opt/fpt/nfs_export_smoke.sh /opt/fpt/fsm_crash_smoke.py /opt/fpt/fsm_crash_running_smoke.py
COPY docker/server/fsm_crash_smoke.py /opt/fpt/fsm_crash_smoke.py /opt/fpt/fsm_crash_running_smoke.py
COPY docker/server/fsm_crash_running_smoke.py /opt/fpt/fsm_crash_running_smoke.py
RUN chmod +x /opt/fpt/fptserver /opt/fpt/fpt-agent /opt/fpt/fpt-fsm /opt/fpt/fpt-manager /opt/fpt/entrypoint.sh /opt/fpt/nfs_smoke.py /opt/fpt/nfs_export_smoke.sh /opt/fpt/fsm_crash_smoke.py /opt/fpt/fsm_crash_running_smoke.py

ENV FPT_SMB_USER=backup

ENTRYPOINT ["/opt/fpt/entrypoint.sh"]
CMD ["python3", "/opt/fpt/fsm_smoke.py"]
