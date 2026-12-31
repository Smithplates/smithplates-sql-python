"""Observe the enabled repositories and transaction runners with in-memory providers."""

from collections.abc import Iterator
from contextlib import AbstractAsyncContextManager
from pathlib import Path

import aiosqlite
import psycopg
import pytest
from instrumented.example.postgres import psycopg_transaction_run
from instrumented.example.postgres.task_repository_psycopg import TaskRepositoryPsycopgService
from instrumented.example.sqlite import sqlite_transaction_run
from instrumented.example.sqlite.task_repository_aiosqlite import TaskRepositoryAiosqliteService
from instrumented.example.task_repository_protocol import TaskRepositoryServiceProtocol
from instrumented.smithplates.codegen import _otel_db_metrics
from opentelemetry import metrics, trace
from opentelemetry.sdk.metrics import MeterProvider
from opentelemetry.sdk.metrics.export import InMemoryMetricReader
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter

pytestmark = pytest.mark.integration
MIGRATIONS = Path(__file__).parents[1] / "db/migrations"
OUTCOME = "smithplates.db.transaction.outcome"
type Telemetry = tuple[InMemorySpanExporter, InMemoryMetricReader]


@pytest.fixture
def telemetry(monkeypatch: pytest.MonkeyPatch) -> Iterator[Telemetry]:
    spans = InMemorySpanExporter()
    tracer = TracerProvider()
    tracer.add_span_processor(SimpleSpanProcessor(spans))
    reader = InMemoryMetricReader()
    meter = MeterProvider(metric_readers=[reader])
    monkeypatch.setattr(trace, "get_tracer", tracer.get_tracer)
    monkeypatch.setattr(metrics, "get_meter", meter.get_meter)
    _otel_db_metrics._instruments.cache_clear()
    try:
        yield spans, reader
    finally:
        _otel_db_metrics._instruments.cache_clear()
        tracer.shutdown()
        meter.shutdown()


async def exercise[T](
    repo: TaskRepositoryServiceProtocol[T], group: AbstractAsyncContextManager[T], telemetry: Telemetry, system: str
) -> None:
    with pytest.raises(RuntimeError, match="abort"):
        async with group as tx:
            key = await repo.create_task("test-label", None, None, transaction=tx)
            raise RuntimeError("abort")
    assert await repo.get_task(key) is None

    spans, reader = telemetry
    write, rollback, read = spans.get_finished_spans()
    assert [write.name, rollback.name, read.name] == [
        "TaskRepository.CreateTask",
        f"{system}.transaction",
        "TaskRepository.GetTask",
    ]
    assert write.parent == rollback.context
    assert rollback.attributes and rollback.attributes[OUTCOME] == "rolled_back"
    assert read.attributes and read.attributes[OUTCOME] == "committed"
    assert not rollback.events and "test-label" not in write.to_json()
    data = reader.get_metrics_data()
    assert data
    names = {
        metric.name
        for resource in data.resource_metrics
        for scope in resource.scope_metrics
        for metric in scope.metrics
    }
    assert {
        "smithplates.db.operations",
        "smithplates.db.transaction.commits",
        "smithplates.db.transaction.rollbacks",
    } <= names


@pytest.mark.sqlite
async def test_sqlite_signals(telemetry: Telemetry) -> None:
    async with aiosqlite.connect(":memory:") as conn:
        await conn.executescript((MIGRATIONS / "sqlite/v1_initial_schema.sql").read_text())
        await exercise(
            TaskRepositoryAiosqliteService(conn), sqlite_transaction_run.transaction(conn), telemetry, "sqlite"
        )


@pytest.mark.postgres
async def test_postgres_signals(telemetry: Telemetry, postgres_dsn: str) -> None:
    async with await psycopg.AsyncConnection.connect(postgres_dsn, autocommit=True) as conn:
        await conn.execute((MIGRATIONS / "postgres/v1_initial_schema.sql").read_text())
        await exercise(
            TaskRepositoryPsycopgService(conn), psycopg_transaction_run.transaction(conn), telemetry, "postgresql"
        )


@pytest.mark.postgres
async def test_suppressed_rollback_never_replays_callback(postgres_dsn: str) -> None:
    calls = 0

    async def abort() -> None:
        nonlocal calls
        calls += 1
        raise psycopg.Rollback()

    async with await psycopg.AsyncConnection.connect(postgres_dsn) as conn:
        await psycopg_transaction_run.run(conn, None, abort)
    assert calls == 1
