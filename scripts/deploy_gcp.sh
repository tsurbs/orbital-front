#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROJECT_ID="${GCP_PROJECT_ID:-orbital-front-mp}"
REGION="${GCP_REGION:-us-east1}"
SERVICE="${GCP_SERVICE:-orbital-front-mp}"

echo "[deploy] Checking shared protocol byte-identity..."
diff -u "$REPO_ROOT/src/net/protocol.rs" "$REPO_ROOT/server/src/protocol.rs"

echo "[deploy] Deploying $SERVICE to Google Cloud Run (project=$PROJECT_ID, region=$REGION)..."
gcloud run deploy "$SERVICE" \
  --source "$REPO_ROOT/server" \
  --project "$PROJECT_ID" \
  --region "$REGION" \
  --allow-unauthenticated \
  --min-instances 0 \
  --max-instances 1 \
  --timeout 3600 \
  --concurrency 100 \
  --cpu 1 \
  --memory 512Mi \
  --port 8080 \
  --session-affinity \
  --quiet

SERVICE_URL="$(gcloud run services describe "$SERVICE" \
  --project "$PROJECT_ID" \
  --region "$REGION" \
  --format='value(status.url)')"

echo "[deploy] Live HTTPS URL: $SERVICE_URL"
echo "[deploy] Live WSS   URL: ${SERVICE_URL/https:\/\//wss:\/\/}"
