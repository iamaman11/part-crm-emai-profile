import { useRef, useState, type FormEvent } from 'react';
import {
  archiveClient,
  archiveClientContact,
  mergeClient,
  updateClient,
  upsertClientContact,
} from './api';
import type { ClientHistoryProjection, ClientProjection } from './api';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import { ConfirmAction } from '../../shared/ui/ConfirmAction';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { useDisplayNameField } from '../../shared/ui/useDisplayNameField';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';

function field(form: FormData, name: string): string {
  return String(form.get(name) ?? '').trim();
}

function versionConflict(error: unknown): boolean {
  return error instanceof ApiProblem && error.code === 'version_conflict';
}

type ContactKind = 'EMAIL' | 'PHONE' | 'URL';

type ContactCommand = {
  clientId: string;
  contactPointId: string;
  kind: ContactKind;
  value: string;
  expectedClientVersion: number;
};

type ContactArchiveCommand = Omit<ContactCommand, 'value'>;

type UpdateClientCommand = { clientId: string; displayName: string; expectedClientVersion: number };
type ArchiveClientCommand = { clientId: string; expectedClientVersion: number };

// Match Rust ContactNormalizationVersion::V1. The server remains the sole
// owner of normalization, encryption, version checks and authorization.
function contactInputError(kind: ContactKind, value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return 'Enter a contact value.';
  if (new TextEncoder().encode(trimmed).byteLength > 2048) return 'Contact value is too long.';
  if (kind === 'EMAIL') {
    const at = trimmed.indexOf('@');
    if (new TextEncoder().encode(trimmed).byteLength > 320 || at <= 0 || at === trimmed.length - 1
      || trimmed.indexOf('@', at + 1) !== -1 || /[\x00-\x20\x7f]/.test(trimmed)) {
      return 'Enter an email address with one @ and no spaces.';
    }
  } else if (kind === 'PHONE') {
    if (!/^\+?[0-9 .()\-]+$/.test(trimmed)) {
      return 'Use digits, with an optional leading + and standard separators.';
    }
    const digits = trimmed.replace(/[^0-9]/g, '');
    if (digits.length < 7 || digits.length > 15) return 'Phone number must contain 7–15 digits.';
  } else if (!/^https?:\/\/[^\x00-\x20\x7f]+$/i.test(trimmed)) {
    return 'Enter an http:// or https:// URL without spaces.';
  }
  return null;
}

type MergeInput = {
  targetClientId: string;
  targetVersion: number;
  reason: string;
};
type MergeClientCommand = MergeInput & { clientId: string; expectedSourceVersion: number };

export function ClientMutationPanels({
  tenantId,
  client,
  history,
  onMutated,
}: {
  tenantId: string;
  client: ClientProjection;
  history?: ClientHistoryProjection;
  onMutated: () => Promise<void>;
}) {
  const [contactKind, setContactKind] = useState<ContactKind>('EMAIL');
  const [contactValue, setContactValue] = useState('');
  const [selectedContactId, setSelectedContactId] = useState<string | null>(null);
  const [contactValidationError, setContactValidationError] = useState<string | null>(null);
  const contactValueRef = useRef<HTMLInputElement>(null);
  const submitInProgress = useRef(false);
  const [mergeInput, setMergeInput] = useState<MergeInput>({
    targetClientId: '',
    targetVersion: 1,
    reason: '',
  });
  const activeContacts = history?.contacts.filter((item) => item.status === 'ACTIVE') ?? [];
  const selectedContact = activeContacts.find((item) => item.contactPointId === selectedContactId);
  const ownerMutationDisabled = client.status !== 'ACTIVE';
  const updateName = useDisplayNameField('client');

  const resetContactDraft = () => {
    setSelectedContactId(null);
    setContactKind('EMAIL');
    setContactValue('');
    setContactValidationError(null);
  };
  const update = useLogicalCommandMutation((command: UpdateClientCommand, idempotencyKey) => updateClient(tenantId, command.clientId, {
      displayName: command.displayName,
      expectedClientVersion: command.expectedClientVersion,
    }, idempotencyKey), { onSuccess: onMutated });
  const archive = useLogicalCommandMutation((command: ArchiveClientCommand, idempotencyKey) => archiveClient(tenantId, command.clientId, {
      expectedClientVersion: command.expectedClientVersion,
    }, idempotencyKey), { onSuccess: onMutated });
  const contact = useLogicalCommandMutation((input: ContactCommand, idempotencyKey) =>
      upsertClientContact(tenantId, input.clientId, input.contactPointId, {
        kind: input.kind,
        value: input.value,
        expectedClientVersion: input.expectedClientVersion,
      }, idempotencyKey), { onSuccess: async () => {
        resetContactDraft();
        await onMutated();
      } });
  const contactArchive = useLogicalCommandMutation((input: ContactArchiveCommand, idempotencyKey) =>
      archiveClientContact(tenantId, input.clientId, input.contactPointId, {
        kind: input.kind,
        expectedClientVersion: input.expectedClientVersion,
      }, idempotencyKey), { onSuccess: onMutated });
  const merge = useLogicalCommandMutation((command: MergeClientCommand, idempotencyKey) => mergeClient(tenantId, command.clientId, {
      targetClientId: command.targetClientId,
      expectedSourceVersion: command.expectedSourceVersion,
      expectedTargetVersion: command.targetVersion,
      reason: command.reason,
    }, idempotencyKey), { onSuccess: onMutated });

  // Only an explicit optimistic-version rejection is safe to abandon. A
  // generic 409 can be an idempotency/effect conflict with an unknown write.
  const conflict = versionConflict(contact.error);
  const submitContact = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    // A second click must not allocate another ID while the first command is pending.
    if (ownerMutationDisabled || submitInProgress.current || contact.isPending || contact.isError
      || contactArchive.isPending || contactArchive.isError) return;
    if (selectedContactId !== null && !selectedContact) {
      setContactValidationError('The selected contact is no longer active. Refresh the client.');
      return;
    }
    const error = contactInputError(contactKind, contactValue);
    setContactValidationError(error);
    if (error) {
      contactValueRef.current?.focus();
      return;
    }
    const input: ContactCommand = {
      clientId: client.clientId,
      contactPointId: selectedContactId ?? `contact_${globalThis.crypto.randomUUID().replaceAll('-', '')}`,
      kind: contactKind,
      value: contactValue.trim(),
      expectedClientVersion: client.version,
    };
    submitInProgress.current = true;
    void contact.mutateAsync(input).catch(() => undefined).finally(() => { submitInProgress.current = false; });
  };

  const chooseContact = (contactPointId: string, kind: ContactKind) => {
    contact.reset();
    setSelectedContactId(contactPointId);
    setContactKind(kind);
    setContactValue('');
    setContactValidationError(null);
    contactValueRef.current?.focus();
  };
  return (
    <>
      <details className="panel full-span">
        <summary>Manage client — edit or archive</summary>
        <form
          className="stack-form"
          onSubmit={(event) => {
            event.preventDefault();
            if (ownerMutationDisabled || update.isPending || update.isError) return;
            const displayName = updateName.read(new FormData(event.currentTarget));
            if (!displayName) return;
            update.mutate({ clientId: client.clientId, displayName, expectedClientVersion: client.version });
          }}
        >
          <label htmlFor="client-update-name">Display name</label>
          <input
            id="client-update-name"
            {...updateName.input}
            defaultValue={client.displayName}
            disabled={ownerMutationDisabled || update.isPending}
          />
          {updateName.feedback}
          <button type="submit" disabled={ownerMutationDisabled || update.isPending || update.isError}>Update client</button>
        </form>
        <ConfirmAction
          label="archive client"
          consequence="The client becomes inactive. This does not merge the client and does not grant access elsewhere."
          disabled={ownerMutationDisabled || archive.isPending || archive.isError}
          onConfirm={() => archive.mutateAsync({ clientId: client.clientId, expectedClientVersion: client.version }).then(() => undefined).catch(() => undefined)}
        />
        {update.isError && <div role="alert">
          <p>Client update was not confirmed.</p>
          {versionConflict(update.error) ? (
            <button type="button" onClick={() => { void onMutated().then(() => update.reset()).catch(() => undefined); }}>Refresh client before applying again</button>
          ) : (
            <button type="button" disabled={update.isPending} onClick={() => { void update.retryLatestCommand().catch(() => undefined); }}>Retry original client update</button>
          )}
        </div>}
        {archive.isError && <div role="alert">
          <p>Client archive was not confirmed.</p>
          {versionConflict(archive.error) ? (
            <button type="button" onClick={() => { void onMutated().then(() => archive.reset()).catch(() => undefined); }}>Refresh before archiving again</button>
          ) : (
            <button type="button" disabled={archive.isPending} onClick={() => { void archive.retryLatestCommand().catch(() => undefined); }}>Retry original client archive</button>
          )}
        </div>}
        <StatusMessage state={update.error ?? archive.error ?? update.data?.resultCode ?? archive.data?.resultCode ?? null} />
      </details>

      <section className="panel full-span">
        <span className="eyebrow">Contact information</span>
        <h2>Contacts</h2>
        {ownerMutationDisabled && <p role="status">Archived or merged clients cannot change contacts.</p>}
        {activeContacts.length > 0 ? (
          <ul className="client-contact-list">
            {activeContacts.map((item) => (
              <li key={item.contactPointId}>
                <strong>{item.kind === 'EMAIL' ? 'Email' : item.kind === 'PHONE' ? 'Phone' : 'URL'}</strong>
                <span className="muted"> · Protected value</span>
                <button type="button" className="secondary" disabled={ownerMutationDisabled || contact.isPending || contact.isError || contactArchive.isPending || contactArchive.isError}
                  onClick={() => chooseContact(item.contactPointId, item.kind)}>
                  Edit contact
                </button>
                <ConfirmAction
                  label={`archive ${item.kind.toLowerCase()} contact`}
                  consequence="The selected protected contact is retained in history but is no longer active."
                  disabled={ownerMutationDisabled || contact.isPending || contact.isError || contactArchive.isPending || contactArchive.isError}
                  onConfirm={() => contactArchive.mutateAsync({
                    clientId: client.clientId,
                    contactPointId: item.contactPointId,
                    kind: item.kind,
                    expectedClientVersion: client.version,
                  }).then(() => undefined).catch(() => undefined)}
                />
              </li>
            ))}
          </ul>
        ) : <p>No active contacts yet.</p>}
        {history === undefined && <p className="muted">Contact metadata is loading or unavailable.</p>}
        <div className="row-actions">
          <button type="button" className="secondary" disabled={ownerMutationDisabled || contact.isPending || contact.isError || contactArchive.isPending || contactArchive.isError}
            onClick={() => { contact.reset(); resetContactDraft(); contactValueRef.current?.focus(); }}>
            Add contact
          </button>
        </div>
        <form className="stack-form" onSubmit={submitContact}>
          <h3>{selectedContactId === null ? 'Add contact' : 'Update contact'}</h3>
          {selectedContactId !== null && (
            <p className="muted">Enter a replacement value. Protected contact values are never returned by this view.</p>
          )}
          <label htmlFor="client-contact-kind">Type</label>
          <select id="client-contact-kind" name="kind" value={contactKind}
            onChange={(event) => { setContactKind(event.currentTarget.value as ContactKind); setContactValidationError(null); }}
            disabled={ownerMutationDisabled || contact.isPending || selectedContactId !== null}>
            <option value="EMAIL">Email</option>
            <option value="PHONE">Phone</option>
            <option value="URL">URL</option>
          </select>
          <label htmlFor="client-contact-value">Value</label>
          <input ref={contactValueRef} id="client-contact-value" name="value" type="text" maxLength={2048}
            autoComplete="off" value={contactValue}
            aria-invalid={Boolean(contactValidationError)}
            aria-describedby={contactValidationError ? 'client-contact-validation' : undefined}
            onChange={(event) => { setContactValue(event.currentTarget.value); setContactValidationError(null); }}
            disabled={ownerMutationDisabled || contact.isPending || (selectedContactId !== null && !selectedContact)} />
          {contactValidationError && <p id="client-contact-validation" role="alert">{contactValidationError}</p>}
          <button type="submit" disabled={ownerMutationDisabled || contact.isPending || contact.isError || contactArchive.isPending || contactArchive.isError || (selectedContactId !== null && !selectedContact)}>
            {contact.isPending ? 'Saving…' : selectedContactId === null ? 'Save contact' : 'Save replacement'}
          </button>
          {selectedContactId !== null && <button type="button" className="secondary" disabled={contact.isPending || contact.isError} onClick={resetContactDraft}>Cancel editing</button>}
        </form>
        {contact.isError && <div role="alert">
          <p>Contact save was not confirmed. The original contact ID, value, version and request key are retained for a safe retry.</p>
          {conflict ? (
            <button type="button" onClick={() => { void onMutated().then(() => contact.reset()).catch(() => undefined); }}>
              Refresh client and reapply
            </button>
          ) : (
            <button type="button" disabled={contact.isPending} onClick={() => { void contact.retryLatestCommand().catch(() => undefined); }}>
              Retry original contact request
            </button>
          )}
        </div>}
        {contactArchive.isError && <div role="alert">
          <p>Contact archive was not confirmed. Check current status before any new action.</p>
          {versionConflict(contactArchive.error) ? (
            <button type="button" onClick={() => { void onMutated().then(() => contactArchive.reset()).catch(() => undefined); }}>Refresh contacts before archiving again</button>
          ) : (
            <button type="button" disabled={contactArchive.isPending} onClick={() => { void contactArchive.retryLatestCommand().catch(() => undefined); }}>Retry original archive request</button>
          )}
        </div>}
        <StatusMessage state={contact.error ?? contactArchive.error ?? contact.data?.resultCode ?? contactArchive.data?.resultCode ?? null} />
      </section>

      <details className="panel full-span">
        <summary>Merge client — advanced</summary>
        <p>One-way merge. No grant transfer.</p>
        <div className="stack-form">
          <label htmlFor="client-merge-target">Target client ID</label>
          <input
            id="client-merge-target"
            value={mergeInput.targetClientId}
            onChange={(event) => setMergeInput({ ...mergeInput, targetClientId: event.currentTarget.value })}
            placeholder="client_..."
            disabled={ownerMutationDisabled || merge.isPending}
          />
          <label htmlFor="client-merge-version">Target expected version</label>
          <input
            id="client-merge-version"
            type="number"
            min="1"
            value={mergeInput.targetVersion}
            onChange={(event) => setMergeInput({ ...mergeInput, targetVersion: Number(event.currentTarget.value) })}
            disabled={ownerMutationDisabled || merge.isPending}
          />
          <label htmlFor="client-merge-reason">Reason</label>
          <input
            id="client-merge-reason"
            value={mergeInput.reason}
            onChange={(event) => setMergeInput({ ...mergeInput, reason: event.currentTarget.value })}
            maxLength={500}
            disabled={ownerMutationDisabled || merge.isPending}
          />
          <ConfirmAction
            label="merge source client"
            consequence="The source becomes permanently MERGED. Active profile assignments must be reassigned first. Source grants are removed and never transferred to the target."
            disabled={
              ownerMutationDisabled
              || merge.isPending
              || merge.isError
              || !mergeInput.targetClientId.trim()
              || !mergeInput.reason.trim()
              || mergeInput.targetVersion < 1
            }
            onConfirm={() => merge.mutateAsync({
              ...mergeInput,
              clientId: client.clientId,
              expectedSourceVersion: client.version,
              targetClientId: mergeInput.targetClientId.trim(),
              reason: mergeInput.reason.trim(),
            }).then(() => undefined).catch(() => undefined)}
          />
        </div>
        {merge.isError && <div role="alert">
          <p>Client merge was not confirmed.</p>
          {versionConflict(merge.error) ? (
            <button type="button" onClick={() => { void onMutated().then(() => merge.reset()).catch(() => undefined); }}>Refresh before merging again</button>
          ) : (
            <button type="button" disabled={merge.isPending} onClick={() => { void merge.retryLatestCommand().catch(() => undefined); }}>Retry original client merge</button>
          )}
        </div>}
        <StatusMessage state={merge.error ?? merge.data?.resultCode ?? null} />
      </details>
    </>
  );
}
