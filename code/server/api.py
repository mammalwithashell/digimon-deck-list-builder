from contextlib import asynccontextmanager
import os

from server.env import load_project_env

# Load .env before importing modules that read environment variables at import/init time.
load_project_env()

from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware
from slowapi import _rate_limit_exceeded_handler
from slowapi.errors import RateLimitExceeded
from slowapi.middleware import SlowAPIMiddleware

from server.config import settings
from server.workers.training_worker import training_job_worker
from server.ai.worker import ai_task_worker
from server.db.database import init_db
from digimon_engine import CardDatabase, CardRegistry
from server.limiter import limiter
from server.logging_setup import RequestIdMiddleware, configure_logging, configure_sentry
from server.db.routers import admin_ai as admin_ai_router
from server.db.routers import training as training_router
from server.db.routers import assets as assets_router
from server.db.routers import auth as auth_router
from server.db.routers import decks as decks_router
from server.db.routers import friends as friends_router
from server.db.routers import invites as invites_router
from server.db.routers import issues as issues_router
from server.db.routers import patch_notes as patch_notes_router
from server.db.routers import users as users_router
from server.db.routers import admin_models as admin_models_router
from server.db.routers import admin_releases as admin_releases_router
from server.routers import debug_games
from server.routers import dcgo_uploads
from server.routers import deck_tools
from server.routers import desktop_decks
from server.routers import desktop_models
from server.routers import games
from server.routers import health
from server.routers import lobby
from server.routers import matchmaking
from server.routers import recordings
from server.routers import replays
from server.routers import simulations
from server.routers import studio
from server.routers import ws_games
from server.routers import ws_matchmaking
from server.routers import deck_optimizer


@asynccontextmanager
async def lifespan(app: FastAPI):
    settings.assert_production_ready()
    configure_logging()
    configure_sentry()
    await init_db()
    CardDatabase()
    CardRegistry()  # Rust binding: constructor performs lazy init
    worker_enabled = os.getenv("AI_WORKER_DISABLED", "0") != "1"
    if worker_enabled:
        await ai_task_worker.start()
    training_enabled = os.getenv("TRAINING_WORKER_DISABLED", "0") != "1"
    if training_enabled:
        await training_job_worker.start()
    matchmaking_enabled = os.getenv("MATCHMAKING_DISABLED", "0") != "1"
    # Sweep only serves ranked rating-window expansion; skip it when ranked
    # is gated off for alpha.
    sweep_enabled = matchmaking_enabled and matchmaking.ranked_enabled()
    if sweep_enabled:
        await matchmaking.start_sweep()
    yield
    if sweep_enabled:
        await matchmaking.stop_sweep()
    if training_enabled:
        await training_job_worker.stop()
    if worker_enabled:
        await ai_task_worker.stop()


app = FastAPI(lifespan=lifespan)

app.state.limiter = limiter
app.add_exception_handler(RateLimitExceeded, _rate_limit_exceeded_handler)
app.add_middleware(SlowAPIMiddleware)
app.add_middleware(RequestIdMiddleware)

app.add_middleware(
    CORSMiddleware,
    allow_origins=settings.cors_origins,
    allow_credentials=True,
    allow_methods=["*"],
    allow_headers=["*"],
)

# Engine-only routers register FIRST so their explicit `/decks/parse`,
# `/decks/validate`, `/decks/tested-cards` win over the DB router's
# `/decks/{deck_id}` catch-all (which would treat the literal path
# segment "tested-cards" as a deck_id and 401 on the auth middleware).
app.include_router(deck_tools.router)
app.include_router(desktop_decks.router)
app.include_router(desktop_models.router)
# Rust-backed scenario-staging debug router (add-ui-scenario-test-substrate).
# Engine-only (no DB/auth), `/debug` prefix. Registered with the engine
# routers so the browser-test workflow can reach it without DEBUG_MODE; it
# only stages in-memory games and cannot touch persisted data.
app.include_router(debug_games.router)
app.include_router(studio.router)

# DB-backed routers
app.include_router(auth_router.router)
app.include_router(users_router.router)
app.include_router(decks_router.router)
app.include_router(friends_router.router)
app.include_router(assets_router.router)
app.include_router(issues_router.router)
app.include_router(patch_notes_router.router)
app.include_router(invites_router.router)
app.include_router(admin_models_router.admin_router)
app.include_router(admin_models_router.public_router)
app.include_router(admin_releases_router.admin_router)
app.include_router(admin_ai_router.router)
app.include_router(training_router.router)

# Domain routers (REST-first, with legacy aliases inside each module)
app.include_router(health.router)
app.include_router(simulations.router)
app.include_router(games.router)
app.include_router(recordings.router)
app.include_router(dcgo_uploads.router)
app.include_router(replays.router)
app.include_router(lobby.router)
app.include_router(matchmaking.router)
app.include_router(ws_games.router)
app.include_router(ws_matchmaking.router)
app.include_router(deck_optimizer.router)
