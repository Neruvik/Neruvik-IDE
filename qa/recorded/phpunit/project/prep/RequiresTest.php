<?php
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

final class RequiresTest extends TestCase
{
    /** @requires extension nope */
    #[RequiresPhpExtension('nope')]
    public function testNeeds(): void { self::assertTrue(true); }
    public function testFree(): void { self::assertTrue(true); }
}
