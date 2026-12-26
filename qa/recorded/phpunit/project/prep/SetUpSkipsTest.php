<?php
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

final class SetUpSkipsTest extends TestCase
{
    protected function setUp(): void { self::markTestSkipped('not here'); }
    public function testPlain(): void { self::assertTrue(true); }
}
