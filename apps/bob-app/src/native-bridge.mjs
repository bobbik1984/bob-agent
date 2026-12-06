import { invoke, isTauri } from '@tauri-apps/api/core';
import { createKernelBridge } from './kernel-bridge.mjs';
import { httpInvoke, isBobNodeRuntime } from './http-bridge.mjs';
import {
  getHomeModeState,
  HOME_MODE_REMOTE,
  shouldRouteCommandToRemoteHome,
} from './home-mode.mjs';
import {
  buildOfflineQueuedReceipt,
  enqueueRemoteHomeOutbox,
  flushRemoteHomeOutbox,
  isOutboxQueueableCommand,
  isRetryableRemoteHomeNetworkError,
  listRemoteHomeOutbox,
} from './remote-home-outbox.mjs';

export function createUnifiedInvoker({
  isTauriFn = isTauri,
  invokeFn = invoke,
  httpInvokeFn = httpInvoke,
  getHomeModeFn = getHomeModeState,
  outboxStorage = null,
} = {}) {
  return async function unifiedInvoke(command, args) {
    if (isTauriFn()) {
      const hm = getHomeModeFn?.();
      if (
        hm?.mode === HOME_MODE_REMOTE &&
        hm?.remoteOrigin &&
        shouldRouteCommandToRemoteHome(command)
      ) {
        const cleanArgs = args ?? {};
        try {
          return await invokeFn('app_remote_home_rpc', {
            origin: hm.remoteOrigin,
            command,
            args: cleanArgs,
          });
        } catch (err) {
          if (isOutboxQueueableCommand(command) && isRetryableRemoteHomeNetworkError(err)) {
            enqueueRemoteHomeOutbox(
              { origin: hm.remoteOrigin, command, args: cleanArgs },
              outboxStorage,
            );
            return buildOfflineQueuedReceipt(command, cleanArgs);
          }
          throw err;
        }
      }
      return invokeFn(command, args);
    }
    return httpInvokeFn(command, args);
  };
}

export async function flushActiveRemoteHomeOutbox({
  invokeFn = invoke,
  getHomeModeFn = getHomeModeState,
  storage = null,
} = {}) {
  const hm = getHomeModeFn?.();
  if (hm?.mode !== HOME_MODE_REMOTE || !hm?.remoteOrigin) {
    return {
      flushed: 0,
      remaining: listRemoteHomeOutbox({ storage }).length,
      skipped: true,
    };
  }
  return flushRemoteHomeOutbox({
    origin: hm.remoteOrigin,
    invokeRemoteFn: (origin, command, args) =>
      invokeFn('app_remote_home_rpc', { origin, command, args }),
    storage,
  });
}

if (typeof window !== 'undefined' && typeof window.addEventListener === 'function' && isTauri()) {
  const triggerOutboxFlush = () => {
    const hm = getHomeModeState();
    if (
      hm?.mode === HOME_MODE_REMOTE &&
      hm?.remoteOrigin &&
      listRemoteHomeOutbox({ origin: hm.remoteOrigin }).length > 0
    ) {
      void flushActiveRemoteHomeOutbox().catch(() => {});
    }
  };
  window.addEventListener('online', triggerOutboxFlush);
  window.addEventListener('focus', triggerOutboxFlush);
}

function isHostAvailable() {
  return Boolean(isTauri() || isBobNodeRuntime());
}

const unifiedInvoke = createUnifiedInvoker();

export const kernelBridge = createKernelBridge(unifiedInvoke, isHostAvailable);
