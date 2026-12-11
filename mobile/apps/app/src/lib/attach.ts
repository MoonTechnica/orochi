import * as ImagePicker from 'expo-image-picker';
import * as DocumentPicker from 'expo-document-picker';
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

/** Photos from the library; empty when the person chose none or refused access. */
export async function pickPhotos(room: number): Promise<Outgoing[] | 'denied'> {
  const asked = await ImagePicker.requestMediaLibraryPermissionsAsync();
  if (!asked.granted) return 'denied';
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

/** A file's bytes as base64, read now if the picker did not give them. */
export async function bytesOf(file: Outgoing): Promise<string> {
  return file.base64 ?? (await new File(file.uri).base64());
}
