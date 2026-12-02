from __future__ import annotations

from typing import TYPE_CHECKING, Any

from medousa._decode import decode
from medousa._ops import op_path, op_path_query
from medousa.types import (
    DeriveSessionRequest,
    DeriveSessionResponse,
    SessionAppendTurnRequest,
    SessionAppendTurnResponse,
    SessionDeleteResponse,
    SessionHistoryListResponse,
    SessionHistoryResponse,
    SessionSetDisplayNameRequest,
    SessionSetDisplayNameResponse,
    SessionTranscriptSearchResponse,
)

if TYPE_CHECKING:
    from medousa.sync.client import MedousaClientSync


class SessionsApiSync:
    def __init__(self, client: MedousaClientSync) -> None:
        self._client = client

    def list(
        self,
        limit: int = 50,
        *,
        include_sidebar: bool = False,
        q: str | None = None,
        cursor: str | None = None,
    ) -> SessionHistoryListResponse:
        params = [("limit", str(limit))]
        if include_sidebar:
            params.append(("include_sidebar", "true"))
        if q:
            params.append(("q", q))
        if cursor:
            params.append(("cursor", cursor))
        value = self._client._transport.get_json(
            self._client.base_url,
            op_path_query("sessions.get", params),
        )
        return decode(SessionHistoryListResponse, value)

    def search_transcripts(
        self,
        query: str,
        limit: int = 20,
    ) -> SessionTranscriptSearchResponse:
        value = self._client._transport.get_json(
            self._client.base_url,
            op_path_query(
                "sessions.search.get",
                [("q", query), ("limit", str(limit))],
            ),
        )
        return decode(SessionTranscriptSearchResponse, value)

    def history(self, session_id: str) -> SessionHistoryResponse:
        value = self._client._transport.get_json(
            self._client.base_url,
            op_path("sessions.by_session_id.history.get", session_id=session_id),
        )
        return decode(SessionHistoryResponse, value)

    def history_page(
        self,
        session_id: str,
        limit: int = 24,
        cursor: str | None = None,
    ) -> SessionHistoryResponse:
        query = [("limit", str(max(1, limit)))]
        if cursor and cursor.strip():
            query.append(("cursor", cursor.strip()))
        value = self._client._transport.get_json(
            self._client.base_url,
            op_path_query(
                "sessions.by_session_id.history.get",
                query,
                session_id=session_id,
            ),
        )
        return decode(SessionHistoryResponse, value)

    def derive(
        self,
        request: DeriveSessionRequest,
        idempotency_key: str,
    ) -> DeriveSessionResponse:
        value = self._client._transport.post_json_with_headers(
            self._client.base_url,
            op_path("sessions.derive.post"),
            request.model_dump(mode="json"),
            {"Idempotency-Key": idempotency_key},
        )
        return decode(DeriveSessionResponse, value)

    def set_display_name(
        self,
        session_id: str,
        display_name: str,
    ) -> SessionSetDisplayNameResponse:
        body = SessionSetDisplayNameRequest(display_name=display_name)
        value = self._client._transport.put_json(
            self._client.base_url,
            op_path("sessions.by_session_id.name.put", session_id=session_id),
            body.model_dump(mode="json"),
        )
        return decode(SessionSetDisplayNameResponse, value)

    def append_turn(
        self,
        session_id: str,
        request: SessionAppendTurnRequest,
    ) -> SessionAppendTurnResponse:
        value = self._client._transport.post_json(
            self._client.base_url,
            op_path("sessions.by_session_id.turns.post", session_id=session_id),
            request.model_dump(mode="json"),
        )
        return decode(SessionAppendTurnResponse, value)

    def delete(self, session_id: str) -> SessionDeleteResponse:
        value = self._client._transport.delete_json(
            self._client.base_url,
            op_path("sessions.by_session_id.delete", session_id=session_id),
        )
        return decode(SessionDeleteResponse, value)

    def list_turns(self, session_id: str) -> SessionHistoryResponse:
        value = self._client._transport.get_json(
            self._client.base_url,
            op_path("sessions.by_session_id.turns.get", session_id=session_id),
        )
        return decode(SessionHistoryResponse, value)

    def active_turn(self, session_id: str) -> dict[str, Any]:
        return self._client._transport.get_json(
            self._client.base_url,
            op_path("sessions.by_session_id.active_turn.get", session_id=session_id),
        )

    def cancel_active_turn(self, session_id: str) -> dict[str, Any]:
        return self._client._transport.post_empty_json(
            self._client.base_url,
            op_path("sessions.by_session_id.active_turn.post", session_id=session_id),
        )
