import { codeOf, describeDownloadError, downloadRatio } from '../downloadErrors';

describe('describeDownloadError', () => {
  it('says what to do about an expired link, a missing file and a dropped connection', () => {
    expect(describeDownloadError('EXPIRED')).toMatch(/expired/i);
    expect(describeDownloadError('NOT_FOUND')).toMatch(/no longer available/i);
    expect(describeDownloadError('NETWORK')).toMatch(/internet/i);
    expect(describeDownloadError('INCOMPLETE')).toMatch(/nothing was saved/i);
    expect(describeDownloadError('TOO_LARGE')).toMatch(/larger than expected/i);
  });
  it('explains storage, permission and access problems', () => {
    expect(describeDownloadError('STORAGE')).toMatch(/space|Downloads/);
    expect(describeDownloadError('PERMISSION')).toMatch(/storage access/i);
    expect(describeDownloadError('UNAVAILABLE')).toMatch(/access/i);
  });
  it('distinguishes a server fault from a refusal', () => {
    expect(describeDownloadError('HTTP_503')).toMatch(/server had a problem/i);
    expect(describeDownloadError('HTTP_400')).toMatch(/refused/i);
  });
  it('has a plain fallback and never echoes anything url-like', () => {
    expect(describeDownloadError('SOMETHING_NEW')).toBe("The file couldn't be downloaded.");
    expect(describeDownloadError(undefined)).toBe("The file couldn't be downloaded.");
  });
});

describe('codeOf / downloadRatio', () => {
  it('reads the code a native rejection carries', () => {
    expect(codeOf({ code: 'EXPIRED', message: 'x' })).toBe('EXPIRED');
    expect(codeOf(new Error('boom'))).toBeUndefined();
    expect(codeOf(null)).toBeUndefined();
  });
  it('is 0..1, or null when the size is unknown, never above 1', () => {
    expect(downloadRatio(50, 200)).toBe(0.25);
    expect(downloadRatio(500, 200)).toBe(1);
    expect(downloadRatio(10, -1)).toBeNull();
    expect(downloadRatio(10, 0)).toBeNull();
    expect(downloadRatio(Number.NaN, 10)).toBeNull();
  });
});
