<?php
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

final class SetUpFailsTest extends TestCase
{
    protected function setUp(): void { throw new RuntimeException('no service'); }
    public function testPlain(): void { self::assertTrue(true); }
    /** @dataProvider sets */
    #[DataProvider('sets')]
    public function testSets(int $a): void { self::assertTrue(true); }
    public static function sets(): array { return [[1], 'two' => [2]]; }
}
