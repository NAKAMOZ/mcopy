FROM alpine:3.23

RUN apk add --no-cache samba-server samba-common-tools \
    && adduser -D -H -s /sbin/nologin mcopy \
    && mkdir -p /run/samba /share \
    && chown mcopy:mcopy /share \
    && command -v smbpasswd && command -v smbd

COPY smb.conf /etc/samba/smb.conf
CMD ["smbd", "--foreground", "--no-process-group", "--debug-stdout"]
