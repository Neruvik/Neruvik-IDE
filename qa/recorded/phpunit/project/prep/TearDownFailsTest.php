<?php
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

final class TearDownFailsTest extends TestCase
{
    protected function tearDown(): void { throw new RuntimeException('cannot clean'); }
    public function testPlain(): void { self::assertTrue(true); }
}
