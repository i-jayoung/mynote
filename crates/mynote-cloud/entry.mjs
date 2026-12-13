// Miniflare 4.20260730 predates the custom spans API used by worker-rs.
import {tracing} from 'cloudflare:workers';
if (tracing && !tracing.getActiveSpan) tracing.getActiveSpan = () => undefined;
export {default, Coordinator} from './index.js';
