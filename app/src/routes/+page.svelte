<script lang="ts">
	// Deliberately plain: no styling or layout decisions. The look is
	// designed separately; this page only proves the commands work.
	import * as api from '#lib/api.ts';
	import type { GameRow, PendingChoice, PendingRow, VersionRow } from '#lib/api.ts';

	let games: GameRow[] = $state([]);
	let selected: GameRow | null = $state(null);
	let versions: VersionRow[] = $state([]);
	let pendingSaves: PendingRow[] = $state([]);
	let status = $state('');
	let busy = $state(false);

	let newTitle = $state('');
	let newExecutable = $state('');
	let savePaths = $state('');
	let replaceUnsaved = $state(false);

	async function run(label: string, action: () => Promise<unknown>) {
		busy = true;
		status = `${label}…`;
		try {
			await action();
			status = `${label}: done.`;
		} catch (error) {
			status = `${label} failed: ${error}`;
		} finally {
			busy = false;
			await refresh();
		}
	}

	async function refresh() {
		try {
			games = await api.listGames();
			pendingSaves = await api.pending();
			if (selected) {
				const id = selected.id;
				selected = games.find((g) => g.id === id) ?? null;
				versions = selected ? await api.history(id) : [];
			}
		} catch (error) {
			status = `Could not load: ${error}`;
		}
	}

	async function select(game: GameRow) {
		selected = game;
		versions = [];
		await refresh();
	}

	function addGame(event: SubmitEvent) {
		event.preventDefault();
		const title = newTitle.trim();
		if (!title) return;
		run(`Add ${title}`, async () => {
			await api.addGame(title, newExecutable.trim() || null);
			newTitle = '';
			newExecutable = '';
		});
	}

	function setSaves(event: SubmitEvent) {
		event.preventDefault();
		if (!selected) return;
		const game = selected.id;
		const paths = savePaths
			.split('\n')
			.map((p) => p.trim())
			.filter((p) => p.length > 0);
		run('Set save locations', () => api.setSaves(game, paths));
	}

	function resolve(row: PendingRow, choice: PendingChoice) {
		run(`${choice} for ${row.title}`, () => api.resolvePending(row.game, choice));
	}

	refresh();
</script>

<h1>Firekeeper</h1>
<p>{status}</p>

<h2>Library</h2>
{#if games.length === 0}
	<p>No games yet.</p>
{:else}
	<table>
		<thead>
			<tr><th>ID</th><th>Title</th><th>Runner</th><th>Saves</th><th></th></tr>
		</thead>
		<tbody>
			{#each games as game (game.id)}
				<tr>
					<td>{game.short_id}</td>
					<td>{game.title}</td>
					<td>{game.runner}</td>
					<td>{game.saves}</td>
					<td><button onclick={() => select(game)} disabled={busy}>Open</button></td>
				</tr>
			{/each}
		</tbody>
	</table>
{/if}

<h2>Add a game</h2>
<form onsubmit={addGame}>
	<label>Title <input bind:value={newTitle} /></label>
	<label>Executable <input bind:value={newExecutable} placeholder="optional" /></label>
	<button type="submit" disabled={busy}>Add</button>
</form>

{#if selected}
	<h2>{selected.title}</h2>
	<p>
		<button onclick={() => run('Launch', () => api.launch(selected!.id))} disabled={busy || !selected.has_executable}>
			Play
		</button>
		<button onclick={() => run('Back up', () => api.backup(selected!.id))} disabled={busy}>Back up</button>
		<button
			onclick={() => run('Restore the latest version', () => api.restore(selected!.id, null, replaceUnsaved))}
			disabled={busy}
		>
			Restore latest
		</button>
		<label><input type="checkbox" bind:checked={replaceUnsaved} /> Replace changes that were never backed up</label>
	</p>

	<form onsubmit={setSaves}>
		<label>
			Save folders (one per line)
			<textarea bind:value={savePaths} rows="3"></textarea>
		</label>
		<button type="submit" disabled={busy}>Set save locations</button>
	</form>

	<h3>History</h3>
	{#if versions.length === 0}
		<p>No backups.</p>
	{:else}
		<table>
			<thead>
				<tr><th>Version</th><th>Created</th><th>Device</th><th>Files</th><th>Size</th><th>Notes</th><th></th></tr>
			</thead>
			<tbody>
				{#each versions as version (version.id)}
					<tr>
						<td>{version.short_id}</td>
						<td>{version.created_at}</td>
						<td>{version.this_device ? 'this device' : 'other device'}</td>
						<td>{version.files}</td>
						<td>{version.size} B</td>
						<td>
							{[version.latest && 'latest', version.synced_here && 'synced here', version.pinned && 'pinned']
								.filter(Boolean)
								.join(', ')}
						</td>
						<td>
							<button
								onclick={() =>
									run(`Restore ${version.short_id}`, () =>
										api.restore(selected!.id, version.id, replaceUnsaved)
									)}
								disabled={busy}
							>
								Restore
							</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{/if}
{/if}

<h2>Pending saves</h2>
{#if pendingSaves.length === 0}
	<p>None.</p>
{:else}
	<ul>
		{#each pendingSaves as row (row.game)}
			<li>
				{row.title} (noticed {row.detected_at}){row.kept ? `, kept aside in ${row.kept}` : ''}
				<button onclick={() => resolve(row, 'overwrite-cloud')} disabled={busy}>Overwrite cloud</button>
				<button onclick={() => resolve(row, 'overwrite-local')} disabled={busy}>Overwrite local</button>
				<button onclick={() => resolve(row, 'keep-both')} disabled={busy}>Keep both</button>
			</li>
		{/each}
	</ul>
{/if}
