#import <Foundation/Foundation.h>
#import <Security/Security.h>

OSStatus chat_keychain_write(const char *service, const char *account, const uint8_t *bytes, size_t count) {
    @autoreleasepool {
        NSDictionary *key = @{
            (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService: [NSString stringWithUTF8String:service],
            (__bridge id)kSecAttrAccount: [NSString stringWithUTF8String:account],
            (__bridge id)kSecAttrSynchronizable: @NO
        };
        NSDictionary *value = @{(__bridge id)kSecValueData: [NSData dataWithBytes:bytes length:count]};
        OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)key, (__bridge CFDictionaryRef)value);
        if (status != errSecItemNotFound) return status;
        NSMutableDictionary *item = [key mutableCopy];
        [item addEntriesFromDictionary:value];
        item[(__bridge id)kSecAttrAccessible] = (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
        return SecItemAdd((__bridge CFDictionaryRef)item, NULL);
    }
}
