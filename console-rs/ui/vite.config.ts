import { defineConfig } from 'vite'

// Keep every route available at first paint. Vite modulepreloads React in
// parallel with the UI instead of fetching code on the first menu click.
export default defineConfig({
  build: {
    rollupOptions: {
      output: {
        manualChunks: {
          react: ['react', 'react-dom/client', 'react/jsx-runtime'],
          icons: ['lucide-react'],
        },
      },
    },
  },
})
