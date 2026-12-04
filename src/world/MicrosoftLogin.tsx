import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useFoundation } from '../app/context';
import { Modal } from '../components/Modal';
import { ErrorNotice } from '../components/ui';
import { normalizeError, type BackendError } from '../services/backend';
type Challenge = { ticket: string; userCode: string; interval: number; verification: string };

export function MicrosoftLogin({
  id,
  nickname,
  linked,
}: {
  id: string;
  nickname: string;
  linked: boolean;
}) {
  const { desktop, data, reload } = useFoundation();
  const ru = data.settings.values.locale === 'ru-RU';
  const [available, setAvailable] = useState(false);
  const [challenge, setChallenge] = useState<Challenge | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<BackendError | null>(null);
  const mounted = useRef(true);
  const [confirmUnlink, setConfirmUnlink] = useState(false);
  useEffect(() => {
    mounted.current = true;
    if (desktop)
      void invoke<boolean>('microsoft_available')
        .then((v) => {
          if (mounted.current) setAvailable(v);
        })
        .catch(() => {});
    return () => {
      mounted.current = false;
    };
  }, [desktop]);
  useEffect(() => {
    if (!challenge) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    let delay = challenge.interval * 1000;
    const poll = async () => {
      try {
        const ok = await invoke<boolean>('microsoft_poll', { ticket: challenge.ticket });
        if (!active) return;
        delay = challenge.interval * 1000;
        setError(null);
        if (ok) {
          setChallenge(null);
          await reload();
        } else timer = setTimeout(() => void poll(), delay);
      } catch (reason) {
        if (active) {
          const failure = normalizeError(reason);
          setError(failure);
          if (failure.code === 'NETWORK') {
            delay = Math.min(60000, delay * 2);
            timer = setTimeout(() => void poll(), delay);
          } else setChallenge(null);
        }
      }
    };
    timer = setTimeout(() => void poll(), challenge.interval * 1000);
    return () => {
      active = false;
      clearTimeout(timer);
      void invoke('microsoft_cancel', { ticket: challenge.ticket }).catch(() => {});
    };
  }, [challenge, reload]);
  async function begin() {
    setBusy(true);
    setError(null);
    try {
      const c = await invoke<Challenge>('microsoft_begin', { profile: id });
      if (mounted.current) setChallenge(c);
      else await invoke('microsoft_cancel', { ticket: c.ticket });
    } catch (e) {
      if (mounted.current) setError(normalizeError(e));
    } finally {
      if (mounted.current) setBusy(false);
    }
  }
  async function unlink() {
    setBusy(true);
    setError(null);
    try {
      await invoke('microsoft_unlink', { profile: id });
      setConfirmUnlink(false);
      await reload();
    } catch (reason) {
      setError(normalizeError(reason));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="ms-login">
      {available ? (
        <button
          className="button secondary"
          disabled={busy || !!challenge}
          onClick={() => void begin()}
        >
          {linked
            ? ru
              ? 'Повторить вход Microsoft'
              : 'Sign in again'
            : ru
              ? 'Войти через Microsoft'
              : 'Sign in with Microsoft'}
        </button>
      ) : (
        <small>
          {ru
            ? 'Вход Microsoft требует регистрации приложения Sporium.'
            : 'Microsoft sign-in requires a registered Sporium app.'}
        </small>
      )}
      {linked && (
        <button className="button secondary" disabled={busy || !!challenge} onClick={() => setConfirmUnlink(true)}>
          {ru ? 'Отвязать Microsoft' : 'Unlink Microsoft'}
        </button>
      )}
      {confirmUnlink && (
        <Modal title={ru ? 'Отвязать Microsoft?' : 'Unlink Microsoft?'} onClose={() => setConfirmUnlink(false)}>
          <p>{ru ? 'Профиль сохранится, но UUID станет локальным. Инвентарь и прогресс могут отличаться.' : 'The profile stays, but its UUID becomes offline. Inventory and progress may differ.'}</p>
          <button className="button secondary" disabled={busy} onClick={() => setConfirmUnlink(false)}>{ru ? 'Отмена' : 'Cancel'}</button>
          <button className="button primary" disabled={busy} onClick={() => void unlink()}>{ru ? 'Отвязать' : 'Unlink'}</button>
        </Modal>
      )}
      {error && <ErrorNotice error={error} />}
      {challenge && (
        <Modal
          title={ru ? 'Вход Microsoft' : 'Microsoft sign-in'}
          onClose={() => setChallenge(null)}
        >
          <p>
            {ru
              ? linked ? 'Введите код и выберите ранее привязанный аккаунт Minecraft (прежний ник)' : 'На странице Microsoft введите код и выберите аккаунт Minecraft с ником'
              : linked ? 'Enter this code and choose the previously linked Minecraft account (previous name)' : 'Enter this code on the Microsoft page and choose the Minecraft account named'}{' '}
            <b>{nickname}</b>.
          </p>
          <strong className="device-code">{challenge.userCode}</strong>
          <p>{challenge.verification}</p>
        </Modal>
      )}
    </div>
  );
}
