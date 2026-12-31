export interface ResolvedStaticFile {
  status: number;
  realPath?: string;
  contentType: string;
  isHtml: boolean;
  size: number;
}

export interface FuzzyRankItem {
  index: number;
  score: number;
}

export function rewriteViteHtmlAssets(html: string): string;
export function injectIntoHtmlHead(html: string, snippet: string): string;
export function resolveConfinedStaticFile(
  baseRoot: string,
  folderName: string,
  relSegments: string[],
): ResolvedStaticFile;
export function computeExtensionsDirSignature(dir: string): string;
export function trimProcessMemory(pids?: number[]): number;
export function fuzzyRankStrings(query: string, candidates: string[], limit?: number): FuzzyRankItem[];
