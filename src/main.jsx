import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App.jsx';
import './styles.css';

const EDITABLE = 'input, textarea, .selectable';

// A desktop app, not a page: no browser context menu or image dragging outside text.
document.addEventListener('contextmenu', (event) => {
  if (!event.target.closest?.(EDITABLE)) event.preventDefault();
});
document.addEventListener('dragstart', (event) => {
  if (!event.target.closest?.(EDITABLE)) event.preventDefault();
});

createRoot(document.getElementById('root')).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
