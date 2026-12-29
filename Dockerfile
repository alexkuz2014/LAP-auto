FROM python:3.12-slim-bookworm

ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 HOME=/home/lap

RUN apt-get update \
    && apt-get install -y --no-install-recommends adb ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin lap \
    && install -d -o lap -g lap -m 0700 /home/lap/.android

WORKDIR /app
COPY --chown=lap:lap lap_auto/ /app/lap_auto/

USER lap
CMD ["python", "-m", "lap_auto"]
