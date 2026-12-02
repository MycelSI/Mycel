/* tslint:disable */
/* eslint-disable */

/**
 * JavaScript-friendly circuit status
 */
export class JsCircuitStatus {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    readonly creating_circuits: number;
    readonly failed_circuits: number;
    readonly has_ready_circuits: boolean;
    readonly is_healthy: boolean;
    readonly ready_circuits: number;
    readonly total_circuits: number;
}

/**
 * JavaScript-friendly HTTP response
 */
export class JsHttpResponse {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    json(): any;
    text(): string;
    readonly body: Uint8Array;
    readonly headers: any;
    readonly status: number;
    readonly url: string;
}

/**
 * JavaScript-friendly TorClient
 */
export class TorClient {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Abort all in-flight operations.
     *
     * This cancels long-running operations like circuit creation and HTTP requests.
     * Operations will reject with a "CANCELLED" error code.
     * Unlike `close()`, this does not clean up resources - the client can still be used.
     */
    abort(): void;
    /**
     * Close the Tor client
     */
    close(): Promise<any>;
    close_rust(): Promise<void>;
    static create(options: TorClientOptions): Promise<TorClient>;
    /**
     * Make a one-time fetch request (static method)
     */
    static fetchOneTime(snowflake_url: string, url: string, connection_timeout?: number | null, circuit_timeout?: number | null): Promise<any>;
    /**
     * Make a fetch (GET) request through Tor
     */
    fetch(url: string): Promise<any>;
    static fetch_one_time_rust(snowflake_url: string, url: string, connection_timeout?: bigint | null, circuit_timeout?: bigint | null): Promise<JsHttpResponse>;
    fetch_rust(url: string): Promise<JsHttpResponse>;
    /**
     * Get circuit relay information
     */
    getCircuitRelays(): Promise<any>;
    /**
     * Get circuit status string
     */
    getCircuitStatusString(): Promise<any>;
    /**
     * Get circuit status
     */
    getCircuitStatus(): Promise<any>;
    get_circuit_status_string_rust(): Promise<string>;
    /**
     * Check if the client has been aborted.
     */
    isAborted(): boolean;
    constructor(options: TorClientOptions);
    /**
     * Make a POST request with JSON body and Content-Type header (convenience for JSON-RPC)
     */
    postJson(url: string, json_body: string): Promise<any>;
    /**
     * Make a POST request through Tor
     */
    post(url: string, body: Uint8Array | number[]): Promise<any>;
    post_rust(url: string, body: Uint8Array | number[]): Promise<JsHttpResponse>;
    /**
     * Mycel: HTTP request whose response is handed over as it arrives. `on_head(status,
     * [[name, value], ...])` is called once, then `on_data(Uint8Array)` for each piece of the
     * body. The promise resolves when the response is complete.
     */
    requestStream(method: string, url: string, headers: any, body: Uint8Array | number[] | null | undefined, on_head: Function, on_data: Function): Promise<any>;
    /**
     * Make a generic HTTP request with full control over method, headers, body, and timeout
     */
    request(method: string, url: string, headers: any, body?: Uint8Array | number[] | null, timeout_ms?: number | null): Promise<any>;
    /**
     * Update the circuit
     */
    updateCircuit(deadline_ms: number): Promise<any>;
    update_circuit_rust(deadline_ms: bigint): Promise<void>;
    /**
     * Wait for circuit to be ready
     */
    waitForCircuit(): Promise<any>;
    wait_for_circuit_rust(): Promise<void>;
}

/**
 * JavaScript-friendly options for TorClient
 */
export class TorClientOptions {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Create options for Snowflake bridge (default)
     */
    constructor(snowflake_url: string);
    /**
     * Create options for Snowflake bridge via WebRTC (more censorship resistant)
     */
    static snowflakeWebRtc(): TorClientOptions;
    /**
     * Create options for WebTunnel bridge
     */
    static webtunnel(url: string, fingerprint: string): TorClientOptions;
    withBridgeFingerprint(fingerprint: string): TorClientOptions;
    withCircuitTimeout(timeout: number): TorClientOptions;
    withCircuitUpdateAdvance(advance: number): TorClientOptions;
    withCircuitUpdateInterval(interval?: number | null): TorClientOptions;
    withConnectionTimeout(timeout: number): TorClientOptions;
    withCreateCircuitEarly(create_early: boolean): TorClientOptions;
}

/**
 * Mycel: the last verified Tor directory, compressed, for the page to keep until next time
 * (`undefined` if there is none yet).
 */
export function exportDirectory(): Uint8Array | undefined;

/**
 * Get version information for display in UI
 */
export function getVersionInfo(): any;

/**
 * Mycel: a directory kept from an earlier visit. It is verified again (signatures of the Tor
 * directory authorities, dates) before use; if it no longer passes, a fresh one is fetched
 * from the bridge. Returns false if the bytes are unreadable.
 */
export function importDirectory(bytes: Uint8Array | number[]): boolean;

/**
 * Initialize the WASM module
 */
export function init(): void;

/**
 * Mycel: base URL of the consensus files (`consensus.txt.br`, `microdescriptors.txt.br`,
 * `authority-certs.txt.br`). They are verified against the Tor directory authorities, so
 * whoever serves them cannot choose our relays.
 */
export function setConsensusUrl(url: string): void;

/**
 * Enable or disable debug-level logging
 */
export function setDebugEnabled(enabled: boolean): void;

/**
 * Set the log callback function for receiving tracing logs in JavaScript
 */
export function setLogCallback(callback: Function): void;

/**
 * Test function for WASM
 */
export function test_wasm(): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_jscircuitstatus_free: (a: number, b: number) => void;
    readonly __wbg_jshttpresponse_free: (a: number, b: number) => void;
    readonly __wbg_torclient_free: (a: number, b: number) => void;
    readonly __wbg_torclientoptions_free: (a: number, b: number) => void;
    readonly exportDirectory: () => [number, number];
    readonly getVersionInfo: () => any;
    readonly importDirectory: (a: number, b: number) => number;
    readonly init: () => [number, number];
    readonly jscircuitstatus_creating_circuits: (a: number) => number;
    readonly jscircuitstatus_failed_circuits: (a: number) => number;
    readonly jscircuitstatus_has_ready_circuits: (a: number) => number;
    readonly jscircuitstatus_is_healthy: (a: number) => number;
    readonly jscircuitstatus_ready_circuits: (a: number) => number;
    readonly jscircuitstatus_total_circuits: (a: number) => number;
    readonly jshttpresponse_body: (a: number) => [number, number];
    readonly jshttpresponse_headers: (a: number) => any;
    readonly jshttpresponse_json: (a: number) => [number, number, number];
    readonly jshttpresponse_status: (a: number) => number;
    readonly jshttpresponse_text: (a: number) => [number, number, number, number];
    readonly jshttpresponse_url: (a: number) => [number, number];
    readonly setConsensusUrl: (a: number, b: number) => void;
    readonly setDebugEnabled: (a: number) => void;
    readonly setLogCallback: (a: any) => void;
    readonly test_wasm: () => [number, number];
    readonly torclient_abort: (a: number) => void;
    readonly torclient_close: (a: number) => any;
    readonly torclient_close_rust: (a: number) => any;
    readonly torclient_create: (a: number) => any;
    readonly torclient_fetch: (a: number, b: number, c: number) => any;
    readonly torclient_fetchOneTime: (a: number, b: number, c: number, d: number, e: number, f: number) => any;
    readonly torclient_fetch_one_time_rust: (a: number, b: number, c: number, d: number, e: number, f: bigint, g: number, h: bigint) => any;
    readonly torclient_fetch_rust: (a: number, b: number, c: number) => any;
    readonly torclient_getCircuitRelays: (a: number) => any;
    readonly torclient_getCircuitStatus: (a: number) => any;
    readonly torclient_getCircuitStatusString: (a: number) => any;
    readonly torclient_get_circuit_status_string_rust: (a: number) => any;
    readonly torclient_isAborted: (a: number) => number;
    readonly torclient_new: (a: number) => any;
    readonly torclient_post: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly torclient_postJson: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly torclient_post_rust: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly torclient_request: (a: number, b: number, c: number, d: number, e: number, f: any, g: number, h: number, i: number) => any;
    readonly torclient_requestStream: (a: number, b: number, c: number, d: number, e: number, f: any, g: number, h: number, i: any, j: any) => any;
    readonly torclient_updateCircuit: (a: number, b: number) => any;
    readonly torclient_update_circuit_rust: (a: number, b: bigint) => any;
    readonly torclient_waitForCircuit: (a: number) => any;
    readonly torclient_wait_for_circuit_rust: (a: number) => any;
    readonly torclientoptions_new: (a: number, b: number) => number;
    readonly torclientoptions_snowflakeWebRtc: () => number;
    readonly torclientoptions_webtunnel: (a: number, b: number, c: number, d: number) => number;
    readonly torclientoptions_withBridgeFingerprint: (a: number, b: number, c: number) => number;
    readonly torclientoptions_withCircuitTimeout: (a: number, b: number) => number;
    readonly torclientoptions_withCircuitUpdateAdvance: (a: number, b: number) => number;
    readonly torclientoptions_withCircuitUpdateInterval: (a: number, b: number) => number;
    readonly torclientoptions_withConnectionTimeout: (a: number, b: number) => number;
    readonly torclientoptions_withCreateCircuitEarly: (a: number, b: number) => number;
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke___js_sys_18692476d2f3c2b9___Function_fn_wasm_bindgen_b5c4bc6febee3560___JsValue_____wasm_bindgen_b5c4bc6febee3560___sys__Undefined___js_sys_18692476d2f3c2b9___Function_fn_wasm_bindgen_b5c4bc6febee3560___JsValue_____wasm_bindgen_b5c4bc6febee3560___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke___wasm_bindgen_b5c4bc6febee3560___JsValue__core_d941ad8722425d2e___result__Result_____wasm_bindgen_b5c4bc6febee3560___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke___web_sys_b21a377b6553a537___features__gen_CloseEvent__CloseEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke___web_sys_b21a377b6553a537___features__gen_CloseEvent__CloseEvent______true__55: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke___web_sys_b21a377b6553a537___features__gen_CloseEvent__CloseEvent______true__56: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke___web_sys_b21a377b6553a537___features__gen_CloseEvent__CloseEvent______true__57: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_b5c4bc6febee3560___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __externref_drop_slice: (a: number, b: number) => void;
    readonly __wbindgen_destroy_closure: (a: number, b: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
