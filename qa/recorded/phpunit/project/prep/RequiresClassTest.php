<?php
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

/** @requires extension nope */
#[RequiresPhpExtension('nope')]
final class RequiresClassTest extends TestCase
{
    public function testNeeds(): void { self::assertTrue(true); }
}
