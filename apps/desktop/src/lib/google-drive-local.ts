/**
 * Contrato preparatorio de lectura local para Google Drive.
 * Solo opera sobre datos sintéticos en memoria; no implementa acceso al proveedor.
 */

export type DrivePermission = 'metadata:read' | 'content:read';

/** Referencia opaca: los consumidores deben devolverla sin interpretarla. */
export interface DriveSourceRef {
  readonly value: string;
}

export interface DriveFile {
  readonly ref: DriveSourceRef;
  readonly name: string;
  readonly mimeType: string;
  readonly modifiedTime: string;
  readonly content?: string;
}

export interface DriveAccountSelection {
  readonly accountId: string;
  readonly fileRefs: readonly DriveSourceRef[];
  readonly permissions: readonly DrivePermission[];
}

export interface DriveFileMetadata {
  readonly ref: DriveSourceRef;
  readonly name: string;
  readonly mimeType: string;
  readonly modifiedTime: string;
}

/** Doble determinista: no expone archivos fuera de las selecciones configuradas. */
export class MemoryGoogleDriveReader {
  private readonly files = new Map<string, Map<string, DriveFile>>();
  private readonly selections = new Map<string, Set<string>>();
  private readonly permissionSets = new Map<string, Set<DrivePermission>>();

  constructor(accounts: readonly { accountId: string; files: readonly DriveFile[]; selection: DriveAccountSelection }[]) {
    for (const account of accounts) {
      if (this.files.has(account.accountId)) throw new Error('Cuenta duplicada');
      if (account.selection.accountId !== account.accountId) throw new Error('La selección pertenece a otra cuenta');
      const byRef = new Map<string, DriveFile>();
      for (const file of account.files) {
        if (byRef.has(file.ref.value)) throw new Error('Referencia de archivo duplicada en la cuenta');
        byRef.set(file.ref.value, structuredClone(file));
      }
      const selected = new Set(account.selection.fileRefs.map(({ value }) => value));
      for (const ref of selected) {
        if (!byRef.has(ref)) throw new Error('La selección contiene una referencia ajena a la cuenta');
      }
      this.files.set(account.accountId, byRef);
      this.selections.set(account.accountId, selected);
      this.permissionSets.set(account.accountId, new Set(account.selection.permissions));
    }
  }

  list(accountId: string): DriveFileMetadata[] {
    const files = this.files.get(accountId);
    const selected = this.selections.get(accountId);
    if (!files || !selected) throw new Error('Cuenta no seleccionada');
    if (!this.hasPermission(accountId, 'metadata:read')) throw new Error('Falta el permiso local metadata:read');
    return [...selected].map((ref) => {
      const file = files.get(ref);
      if (!file) throw new Error('Referencia fuera de la selección');
      return this.metadata(file);
    });
  }

  get(accountId: string, ref: DriveSourceRef): DriveFile {
    const file = this.fileInSelection(accountId, ref);
    if (!this.hasPermission(accountId, 'content:read')) throw new Error('Falta el permiso local content:read');
    return structuredClone(file);
  }

  getMetadata(accountId: string, ref: DriveSourceRef): DriveFileMetadata {
    const file = this.fileInSelection(accountId, ref);
    if (!this.hasPermission(accountId, 'metadata:read')) throw new Error('Falta el permiso local metadata:read');
    return this.metadata(file);
  }

  /** Un destino solo se acepta si está seleccionado dentro de la misma cuenta. */
  assertDestination(accountId: string, destination: DriveSourceRef): void {
    this.fileInSelection(accountId, destination);
  }

  private fileInSelection(accountId: string, ref: DriveSourceRef): DriveFile {
    const files = this.files.get(accountId);
    const selected = this.selections.get(accountId);
    if (!files || !selected) throw new Error('Cuenta no seleccionada');
    if (!selected.has(ref.value)) throw new Error('Referencia fuera de la selección');
    const file = files.get(ref.value);
    if (!file) throw new Error('Referencia fuera de la selección');
    return file;
  }

  private hasPermission(accountId: string, permission: DrivePermission): boolean {
    return this.permissionSets.get(accountId)?.has(permission) ?? false;
  }

  private metadata(file: DriveFile): DriveFileMetadata {
    return {
      ref: structuredClone(file.ref), name: file.name, mimeType: file.mimeType, modifiedTime: file.modifiedTime,
    };
  }
}
