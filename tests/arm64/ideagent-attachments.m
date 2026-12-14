// Built by build/mac-build-arm64-tests.sh (ideagent-attachments.sim); run with
// x86sim --phone PHONE spawn /absolute/path/to/ideagent-attachments.sim. It needs Foundation alone.
#define main ideagent_entry
#import "../../host/ideagent/ideagent.m"
#undef main

// Count the would-be exceptions without relying on any exception logging.
static unsigned undefinedKeys;
@interface XCTAttachmentFutureMetadata : NSObject
@end
@implementation XCTAttachmentFutureMetadata
- (id)valueForUndefinedKey:(NSString *)key {
	undefinedKeys++;
	return nil;
}
@end

// KVC can read fields with no getter. Use that path for the name and the payload.
@interface SerializedAttachment : NSObject {
	NSString *_name;
	NSData *_payload;
}
@end
@implementation SerializedAttachment
- (instancetype)init {
	if ((self = [super init])) {
		_name = @"report";
		_payload = [@"result" dataUsingEncoding:NSUTF8StringEncoding];
	}
	return self;
}
- (NSString *)uniformTypeIdentifier { return @"public.plain-text"; }
- (NSInteger)lifetime { return 1; }
- (NSDate *)timestamp { return [NSDate dateWithTimeIntervalSince1970:42]; }
- (NSDictionary *)userInfo { return @{@"key": @"data"}; }
@end

int main(void) {
	@autoreleasepool {
		NSDictionary *pending = jsonable([XCTAttachmentFutureMetadata new], 0);
		if (undefinedKeys || pending.count != 7 || ![pending[@"class"] isEqualToString:@"XCTAttachmentFutureMetadata"])
			return 1;
		for (NSString *k in @[@"name", @"payload", @"timestamp", @"lifetime", @"uniformTypeIdentifier", @"userInfo"])
			if (pending[k] != [NSNull null])
				return 2;
		NSDictionary *real = jsonable([SerializedAttachment new], 0);
		if (![real[@"name"] isEqualToString:@"report"] || ![real[@"payload"][@"text"] isEqualToString:@"result"])
			return 3;
		if (![real[@"uniformTypeIdentifier"] isEqualToString:@"public.plain-text"] || ![real[@"timestamp"][@"date"] isEqual:@42])
			return 4;
		if (![real[@"lifetime"] isEqual:@1] || ![real[@"userInfo"][@"key"] isEqualToString:@"data"])
			return 5;
		printf("ok: pending attachment without undefined keys, real attachment with payload\n");
		return 0;
	}
}
