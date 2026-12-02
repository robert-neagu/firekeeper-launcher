import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

export default defineConfig({
	// Tauri loads the app from files, so it is built as a static
	// single-page app.
	plugins: [sveltekit({ adapter: adapter() })],
	// Tauri expects a fixed port and shows Rust errors in the terminal.
	clearScreen: false,
	server: { port: 5173, strictPort: true }
});
