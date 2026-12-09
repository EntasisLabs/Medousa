import type {
  AgentModeId,
  AgentModeAvailability,
  AgentModeListResponse,
  AgentModeProposalListResponse,
  AgentModeProposalResponse,
  AgentModeScope,
  AuthorityId,
  CodeIntentContext,
  CreateSessionRequest,
  CreateSessionResponse,
  DaemonRuntimeDescriptor,
  HealthResponse,
  InteractiveTurnRequest,
  InteractiveTurnResponse,
  InteractiveTurnStreamEvent,
  TurnStreamEnvelopeV2,
  TurnStreamEventV2,
  HostTurnContext,
  TurnResourceReference,
  SessionAgentModeResponse,
  SessionCodeBindingResponse,
  SessionCodeProjectResponse,
  SessionHistoryResponse,
  StartSessionCodeProjectRequest,
  TranscriptEntry,
} from "./generated/daemon_api.js";

export type {
  InteractiveTurnRequest,
  InteractiveTurnResponse,
  InteractiveTurnStreamEvent,
  TurnStreamEnvelopeV2,
  TurnStreamEventV2,
  HostTurnContext,
  TurnResourceReference,
  AgentModeId,
  AgentModeAvailability,
  AgentModeListResponse,
  AgentModeProposalListResponse,
  AgentModeProposalResponse,
  AgentModeScope,
  AuthorityId,
  CodeIntentContext,
  CreateSessionRequest,
  CreateSessionResponse,
  DaemonRuntimeDescriptor,
  HealthResponse,
  SessionAgentModeResponse,
  SessionCodeBindingResponse,
  SessionCodeProjectResponse,
  SessionHistoryResponse,
  StartSessionCodeProjectRequest,
  TranscriptEntry,
};

export type MedousaSurface = "vscode" | "neovim" | "obsidian" | "browser";

export interface Position {
  line: number;
  character: number;
}

export interface Diagnostic {
  message: string;
  severity?: "error" | "warning" | "info" | "hint";
  source?: string;
  range?: { start: Position; end: Position };
}

export interface MedousaContext {
  references?: TurnResourceReference[];
  surface: MedousaSurface;
  workspace?: string;
  file?: string;
  language?: string;
  title?: string;
  url?: string;
  pageText?: string;
  documentExcerpt?: string;
  cursor?: Position;
  selection?: { text: string; start?: Position; end?: Position };
  diagnostics?: Diagnostic[];
  vaultRootId?: string;
  notePath?: string;
  sessionId?: string;
  relatedResources?: string[];
}

export interface CapabilityListResponse {
  capabilities?: Array<Record<string, unknown>>;
  [key: string]: unknown;
}

export type { SessionSidebar, SessionSidebarActivity } from "./generated/daemon_api.js";

export interface SessionListOptions extends ClientRequestOptions {
  includeSidebar?: boolean;
  q?: string;
  cursor?: string;
}

export interface SessionSummary {
  sidebar?: import("./generated/daemon_api.js").SessionSidebar | null;
  id?: string;
  session_id?: string;
  display_name?: string | null;
  turns?: number;
  last_timestamp?: string | null;
  preview?: string;
  catalog?: string | null;
  [key: string]: unknown;
}

export interface SessionSetDisplayNameResponse {
  session_id: string;
  display_name: string;
}

export interface SessionDeleteResponse {
  session_id: string;
  deleted: boolean;
  locus_purged?: boolean;
  locus_nodes_deleted?: number;
  cancelled_active_turn?: boolean;
}

export interface VaultWriteRequest {
  path?: string;
  content: string;
  session_id?: string;
  semantic_tags?: string[];
  auto_workshop_tags?: boolean;
}

export interface VaultNote {
  path: string;
  title: string;
  byte_size: number;
  content_hash: string;
  modified_at_utc: string;
  created_at_utc: string;
  tags: string[];
  wikilinks_out: string[];
  backlinks: string[];
  kind?: string;
}

export interface VaultNoteContentResponse {
  note: VaultNote;
  content: string;
}

export interface VaultWriteResponse {
  note: VaultNote;
  created: boolean;
  content?: string;
}

export interface VaultSearchHit {
  note: Pick<VaultNote, "path" | "title" | "modified_at_utc" | "kind">;
  score: number;
  matched_terms: string[];
  snippet?: string | null;
}

export interface VaultSearchResponse {
  query: string;
  hits: VaultSearchHit[];
}

export interface VaultBacklinksResponse {
  path: string;
  backlinks: string[];
}

export type SessionTurn = TranscriptEntry;

export interface ForgeUndertaking {
  id: string;
  title: string;
  brief: string;
  state: string;
  human_phase: string;
  environment?: {
    worktree: string;
    branch: string;
    baseline_oid: string;
    generation: number;
  } | null;
  attempts?: Array<{
    id: string;
    seq: number;
    state: string;
    environment?: {
      worktree: string;
      branch: string;
      baseline_oid: string;
      generation: number;
    } | null;
  }>;
  active_attempt?: string | null;
  active_attempts?: string[];
  allowed_actions?: Record<string, { allowed: boolean; reason?: string | null }>;
}

export interface RuntimeDefaults {
  backend: string;
  provider: string;
  model: string;
  response_depth_mode: string;
  reasoning_effort: string;
  base_url?: string | null;
  stage_routing: Record<string, unknown>;
  [key: string]: unknown;
}

export interface ClientOptions {
  baseUrl: string;
  bearerToken?: string;
  fetch?: typeof globalThis.fetch;
}

export interface StreamOptions {
  signal?: AbortSignal;
  maxReconnectAttempts?: number;
  reconnectDelayMs?: (attempt: number) => number;
  /** Return after a worker/workshop handoff instead of holding the composer. */
  stopOnHandoff?: boolean;
}

export interface ClientRequestOptions {
  signal?: AbortSignal;
}

export interface ClientToolDefinition {
  name: string;
  description?: string;
  input_schema?: Record<string, unknown>;
  output_schema?: Record<string, unknown>;
  effect_class?: "external_read" | "external_write" | "external_side_effect" | string;
}

export type WorldDriverKind =
  | "embedded_browser"
  | "browser_extension"
  | "mobile_browser"
  | "isolated_browser"
  | "native_desktop";

export type WorldDriverTransport =
  | "in_process"
  | "loopback_http"
  | "client_queue"
  | "local_sidecar";

export type WorldDriverCapability =
  | "semantic_observation"
  | "pixel_observation"
  | "navigation"
  | "interaction"
  | "guarded_batch"
  | "human_takeover"
  | "persistent_profile";

export interface WorldDriverRegistration {
  driver_id: string;
  kind: WorldDriverKind;
  surface: "browser" | "desktop" | "application" | "terminal" | "composite";
  ownership: "owned" | "managed" | "attached";
  transport: WorldDriverTransport;
  capabilities: WorldDriverCapability[];
  display_name?: string;
}

export interface ClientRegistrationRequest {
  client_id: string;
  channel_surface: string;
  supports_browser_host: boolean;
  browser_host_url?: string | null;
  tools?: ClientToolDefinition[];
  world_drivers?: WorldDriverRegistration[];
}

export interface ClientRegistrationResponse {
  ok: boolean;
  browser_host_reachable: boolean;
  registered_tools: string[];
  registered_world_drivers: string[];
}

export interface ClientToolRequest {
  request_id: string;
  client_id: string;
  world_driver_id?: string;
  tool_name: string;
  input: Record<string, unknown>;
  turn_id: string;
  created_at_utc: string;
}

export interface ClientToolResultRequest {
  output?: unknown;
  error?: string;
}

export interface ClientToolResultResponse {
  ok: boolean;
  accepted: boolean;
}
