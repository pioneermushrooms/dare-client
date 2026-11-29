# The browser client's WebTransport gateway: browsers can't send UDP, so the page opens a
# WebTransport (HTTP/3) session here and the gateway relays its datagrams to the zone.
FROM python:3.12-slim
WORKDIR /gateway
COPY requirements.txt .
RUN pip install --no-cache-dir -r requirements.txt
COPY gateway.py .
USER nobody
EXPOSE 4443/udp
ENV GATEWAY_BIND=0.0.0.0 GATEWAY_PORT=4443
ENTRYPOINT ["python", "-u", "gateway.py"]
