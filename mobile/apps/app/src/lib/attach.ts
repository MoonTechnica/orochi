import * as ImagePicker from 'expo-image-picker';
import * as DocumentPicker from 'expo-document-picker';
import * as Clipboard from 'expo-clipboard';
import { Platform } from 'react-native';
import { File } from 'expo-file-system';
import { isImageName, MAX_OUTGOING_FILES, outgoingName, type Outgoing } from '@orochi/core';

// Below 1 the picker hands back a JPEG, so a HEIC photo arrives as something every agent reads.
const QUALITY = 0.8;

function fromAsset(asset: ImagePicker.ImagePickerAsset): Outgoing {
  return {
    uri: asset.uri,
    name: outgoingName(asset.uri, asset.fileName, true),
    image: true,
    base64: asset.base64 ?? undefined,
    size: asset.base64 ? undefined : (asset.fileSize ?? undefined),
  };
}

/** Images the person chose in the system picker, without full-library access. */
export async function pickPhotos(room: number): Promise<Outgoing[]> {
  const result = await ImagePicker.launchImageLibraryAsync({
    mediaTypes: ['images'],
    allowsMultipleSelection: true,
    selectionLimit: Math.max(1, Math.min(room, MAX_OUTGOING_FILES)),
    quality: QUALITY,
    base64: true,
  });
  return result.canceled ? [] : result.assets.map(fromAsset);
}

/** A photo taken now. */
export async function takePhoto(): Promise<Outgoing[] | 'denied'> {
  const asked = await ImagePicker.requestCameraPermissionsAsync();
  if (!asked.granted) return 'denied';
  const result = await ImagePicker.launchCameraAsync({ quality: QUALITY, base64: true });
  return result.canceled ? [] : result.assets.map(fromAsset);
}

/** Any file, from Files or another app's provider; copied where the app can read it. */
export async function pickFiles(): Promise<Outgoing[]> {
  const result = await DocumentPicker.getDocumentAsync({
    multiple: true,
    copyToCacheDirectory: true,
  });
  if (result.canceled) return [];
  return result.assets.map((asset) => {
    const name = outgoingName(asset.uri, asset.name);
    return {
      uri: asset.uri,
      name,
      image: isImageName(name, asset.mimeType),
      size: asset.size ?? undefined,
    };
  });
}

/**
 * Whether a picture was copied. A text field's own Paste takes words only, so the composer
 * offers the picture itself. Asking this shows the person nothing; reading the picture does.
 */
export async function clipboardHasPicture(): Promise<boolean> {
  if (Platform.OS === 'web') return false;
  return Clipboard.hasImageAsync().catch(() => false);
}

/** Tells when what is copied changed while the app is open. */
export function watchClipboard(changed: () => void): () => void {
  if (Platform.OS === 'web') return () => {};
  const listening = Clipboard.addClipboardListener(changed);
  return () => listening.remove();
}

/** The copied picture, as a JPEG every agent reads. Nothing where iOS was told not to allow it. */
export async function pastePicture(): Promise<Outgoing[]> {
  const copied = await Clipboard.getImageAsync({ format: 'jpeg', jpegQuality: QUALITY });
  const base64 = copied?.data.slice(copied.data.indexOf(',') + 1);
  if (!copied || !base64) return [];
  return [{ uri: copied.data, name: 'pasted.jpg', image: true, base64 }];
}

/** A file's bytes as base64, read now if the picker did not give them. */
export async function bytesOf(file: Outgoing): Promise<string> {
  return file.base64 ?? (await new File(file.uri).base64());
}
