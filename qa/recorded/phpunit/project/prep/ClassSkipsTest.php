<?php
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

final class ClassSkipsTest extends TestCase
{
    public static function setUpBeforeClass(): void { self::markTestSkipped('no database'); }
    public function testOne(): void { self::assertTrue(true); }
    public function testTwo(): void { self::assertTrue(true); }
}
