// Typed wrappers around the Tauri commands in `src-tauri/src/main.rs`.
// The UI holds no business logic: every action goes through these.
import { invoke } from '@tauri-apps/api/core';

export interface GameRow {
	id: string;
	short_id: string;
	title: string;
	runner: string;
	saves: string;
	has_executable: boolean;
}

export interface VersionRow {
	id: string;
	short_id: string;
	created_at: string;
	this_device: boolean;
	files: number;
	size: number;
	latest: boolean;
	synced_here: boolean;
	pinned: boolean;
}

export interface PendingRow {
	game: string;
	title: string;
	detected_at: string;
	kept: string | null;
}

export type PendingChoice = 'overwrite-cloud' | 'overwrite-local' | 'keep-both';

export const listGames = () => invoke<GameRow[]>('list_games');
export const addGame = (title: string, executable: string | null) =>
	invoke<GameRow>('add_game', { title, executable });
export const setSaves = (game: string, paths: string[]) => invoke<void>('set_saves', { game, paths });
export const backup = (game: string) => invoke<void>('backup', { game });
export const restore = (game: string, version: string | null, replaceUnsaved: boolean) =>
	invoke<void>('restore', { game, version, replaceUnsaved });
export const launch = (game: string) => invoke<void>('launch', { game });
export const history = (game: string) => invoke<VersionRow[]>('history', { game });
export const pending = () => invoke<PendingRow[]>('pending');
export const resolvePending = (game: string, choice: PendingChoice) =>
	invoke<void>('resolve_pending', { game, choice });
