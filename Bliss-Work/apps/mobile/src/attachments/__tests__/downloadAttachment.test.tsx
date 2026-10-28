import { Alert, NativeModules, PermissionsAndroid, Platform, ToastAndroid } from 'react-native';
import { __resetDownloadsForTests, cancelDownload, getDownloadState, startDownload, type DownloadRequest } from '../downloadAttachment';

const native = { download: jest.fn(), cancel: jest.fn(), addListener: jest.fn(), removeListeners: jest.fn() };
const req = (over: Partial<DownloadRequest> = {}): DownloadRequest => ({ id: 'att-1', name: 'Q3 report.pdf', mime: 'application/pdf', size: 5000, url: 'https://signed/att-1', ...over });
const err = (code: string) => Object.assign(new Error(code), { code });
const alertText = () => (Alert.alert as jest.Mock).mock.calls.map((c) => `${c[0]} | ${c[1]}`).join('\n');

beforeEach(() => {
  __resetDownloadsForTests();
  native.download.mockReset();
  native.cancel.mockReset();
  native.download.mockResolvedValue({ uri: 'content://downloads/1', fileName: 'Q3 report.pdf', bytes: 5000 });
  jest.replaceProperty(Platform, 'OS', 'android');
  jest.spyOn(Platform, 'Version', 'get').mockReturnValue(34);
  (NativeModules as any).AttachmentDownload = native;
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
  jest.spyOn(ToastAndroid, 'show').mockImplementation(() => undefined);
  jest.spyOn(PermissionsAndroid, 'request').mockResolvedValue('granted');
});
afterEach(() => {
  __resetDownloadsForTests();
  delete (NativeModules as any).AttachmentDownload;
  jest.restoreAllMocks();
  jest.useRealTimers();
});

describe('startDownload', () => {
  it('saves the file from its signed url under its ORIGINAL name, and tells the person where it went', async () => {
    await startDownload(req());
    expect(native.download).toHaveBeenCalledWith('att-1', 'https://signed/att-1', 'Q3 report.pdf', 'application/pdf', 5000);
    expect(ToastAndroid.show).toHaveBeenCalledWith('Saved to Downloads: Q3 report.pdf', ToastAndroid.LONG);
    expect(getDownloadState('att-1')).toEqual({ status: 'done', fileName: 'Q3 report.pdf' });
    expect(Alert.alert).not.toHaveBeenCalled();
  });

  it('reports the name the system actually gave it if it had to add " (1)"', async () => {
    native.download.mockResolvedValue({ uri: 'content://x', fileName: 'Q3 report (1).pdf', bytes: 5000 });
    await startDownload(req());
    expect(ToastAndroid.show).toHaveBeenCalledWith('Saved to Downloads: Q3 report (1).pdf', ToastAndroid.LONG);
  });

  it('clears the done tick after a moment so the file can be downloaded again', async () => {
    jest.useFakeTimers();
    await startDownload(req());
    expect(getDownloadState('att-1')?.status).toBe('done');
    jest.advanceTimersByTime(3000);
    expect(getDownloadState('att-1')).toBeUndefined();
  });

  it('a second tap while it is downloading does not start another download', async () => {
    let finish!: (v: unknown) => void;
    native.download.mockReturnValue(new Promise((r) => (finish = r)));
    const first = startDownload(req());
    await Promise.resolve();
    expect(getDownloadState('att-1')?.status).toBe('downloading');
    await startDownload(req()); // the duplicate tap
    await startDownload(req());
    expect(native.download).toHaveBeenCalledTimes(1);
    finish({ uri: 'x', fileName: 'Q3 report.pdf', bytes: 1 });
    await first;
    expect(native.download).toHaveBeenCalledTimes(1);
  });

  it('different attachments download independently', async () => {
    await Promise.all([startDownload(req({ id: 'a' })), startDownload(req({ id: 'b', name: 'b.png', mime: 'image/png' }))]);
    expect(native.download).toHaveBeenCalledTimes(2);
  });

  it('an expired link: fetches ONE fresh signed link and retries once, then succeeds', async () => {
    native.download.mockRejectedValueOnce(err('EXPIRED'));
    const refreshUrl = jest.fn(async () => 'https://signed/att-1?fresh');
    await startDownload(req({ refreshUrl }));
    expect(refreshUrl).toHaveBeenCalledTimes(1);
    expect(native.download).toHaveBeenCalledTimes(2);
    expect(native.download.mock.calls[1]![1]).toBe('https://signed/att-1?fresh');
    expect(getDownloadState('att-1')?.status).toBe('done');
    expect(Alert.alert).not.toHaveBeenCalled();
  });

  it('an expired link that cannot be refreshed is explained, and does not loop', async () => {
    native.download.mockRejectedValue(err('EXPIRED'));
    await startDownload(req({ refreshUrl: async () => undefined }));
    expect(native.download).toHaveBeenCalledTimes(1);
    expect(alertText()).toMatch(/expired/i);
    expect(getDownloadState('att-1')).toBeUndefined(); // free to try again
  });

  it('a link that is still expired after the refresh stops there (one retry only)', async () => {
    native.download.mockRejectedValue(err('EXPIRED'));
    await startDownload(req({ refreshUrl: async () => 'https://signed/again' }));
    expect(native.download).toHaveBeenCalledTimes(2);
    expect(alertText()).toMatch(/expired/i);
  });

  it('explains an unavailable file and a dropped connection, with the file name', async () => {
    native.download.mockRejectedValueOnce(err('NOT_FOUND'));
    await startDownload(req());
    expect(alertText()).toMatch(/Q3 report\.pdf[\s\S]*no longer available/);
    (Alert.alert as jest.Mock).mockClear();
    native.download.mockRejectedValueOnce(err('INCOMPLETE'));
    await startDownload(req());
    expect(alertText()).toMatch(/nothing was saved/i);
  });

  it('a failure frees the file for a retry, which works', async () => {
    native.download.mockRejectedValueOnce(err('NETWORK'));
    await startDownload(req());
    expect(getDownloadState('att-1')).toBeUndefined();
    await startDownload(req());
    expect(getDownloadState('att-1')?.status).toBe('done');
    expect(native.download).toHaveBeenCalledTimes(2);
  });

  it('a file with no available url (not yours / not resolved) explains that and never calls the native side', async () => {
    await startDownload(req({ url: undefined }));
    expect(native.download).not.toHaveBeenCalled();
    expect(alertText()).toMatch(/isn't available to you/i);
  });

  it('a cancelled download is silent', async () => {
    native.download.mockRejectedValueOnce(err('CANCELLED'));
    await startDownload(req());
    expect(Alert.alert).not.toHaveBeenCalled();
    expect(getDownloadState('att-1')).toBeUndefined();
  });

  it('Android 10+ needs no storage permission and asks for none', async () => {
    await startDownload(req());
    expect(PermissionsAndroid.request).not.toHaveBeenCalled();
  });

  it('Android 9 and below ask for storage permission first; a refusal downloads nothing', async () => {
    jest.spyOn(Platform, 'Version', 'get').mockReturnValue(28);
    (PermissionsAndroid.request as jest.Mock).mockResolvedValueOnce('denied');
    await startDownload(req());
    expect(PermissionsAndroid.request).toHaveBeenCalledWith(PermissionsAndroid.PERMISSIONS.WRITE_EXTERNAL_STORAGE);
    expect(native.download).not.toHaveBeenCalled();
    expect(alertText()).toMatch(/storage access/i);
    expect(getDownloadState('att-1')).toBeUndefined();

    await startDownload(req()); // granted this time
    expect(native.download).toHaveBeenCalledTimes(1);
  });

  it('is Android-only: elsewhere it says so instead of pretending', async () => {
    jest.replaceProperty(Platform, 'OS', 'ios');
    await startDownload(req());
    expect(native.download).not.toHaveBeenCalled();
    expect(alertText()).toMatch(/only supported on Android/i);
  });
});

describe('cancelDownload', () => {
  it('asks the native side to stop a running download, and ignores an idle one', async () => {
    let finish!: (v: unknown) => void;
    native.download.mockReturnValue(new Promise((r) => (finish = r)));
    const p = startDownload(req());
    await Promise.resolve();
    cancelDownload('att-1');
    expect(native.cancel).toHaveBeenCalledWith('att-1');
    cancelDownload('something-else');
    expect(native.cancel).toHaveBeenCalledTimes(1);
    finish({ uri: 'x', fileName: 'a', bytes: 1 });
    await p;
  });
});
