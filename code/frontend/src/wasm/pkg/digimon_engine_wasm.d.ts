/**
 * Ambient TypeScript types matching `code/digimon-engine-wasm/src/lib.rs`.
 * Replaced automatically when `scripts/build_wasm.sh` runs `wasm-bindgen`.
 */
export default function init(module_or_path?: RequestInfo | URL | Response | BufferSource | WebAssembly.Module): Promise<unknown>;

export function wasm_engine_contracts(): string;
export function wasm_parse_deck(raw: string): string;
export function wasm_validate_deck(main_deck_json: string, egg_deck_json: string, game_mode: string): string;
export function wasm_list_tested_cards(): string;
export function wasm_card_database(): string;
export function wasm_list_formats(): string;
export function wasm_card_legality(card_id: string, game_mode: string): string;
export function wasm_card_legality_bulk(game_mode: string): string;

export class WasmGame {
  constructor(
    deck1_json: string,
    deck2_json: string,
    seed_str: string | undefined,
    human_p1: boolean,
    human_p2: boolean,
  );
  free(): void;
  seed_str(): string;
  current_player_id(): number;
  is_game_over(): boolean;
  is_human_turn(): boolean;
  state_json(): string;
  action_mask(): Float32Array;
  observation_tensor(profile_id: string): Float32Array;
  greedy_action(): number;
  legal_actions_json(): string;
  step_action(action_id: number, actor_label: string): string;
  surrender(player_id: number): string;
  undo_last_human_action(): string;
}
