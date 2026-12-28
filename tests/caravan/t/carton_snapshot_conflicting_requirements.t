# caravan: a cpanfile.snapshot whose dist lists requirements that can't both hold (a bad
# merge: `Qux 1.0` and `Qux < 0.5`, or `Baz == 1.0, != 1.0`) doesn't parse, and `caravan list`
# fails naming the module. Ported from Carton's snapshot_conflicting_requirements.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $head = "# carton snapshot format: version 1.0\nDISTRIBUTIONS\n  Foo-1.0\n    pathname: A/AB/ABC/Foo-1.0.tar.gz\n    provides:\n      Foo 1.0\n    requirements:\n";
for my $case (["two lines for one module", "      Qux 1.0\n      Qux < 0.5\n", 'Qux'], ["one line that excludes itself", "      Baz == 1.0, != 1.0\n", 'Baz']) {
    my($what, $lines, $module) = @$case;
    my $app = cli();
    $app->write_cpanfile("requires 'Foo';\n");
    $app->write_file('cpanfile.snapshot', $head . $lines);
    $app->run("list");
    isnt $app->exit_code, 0, "$what: list fails";
    unlike $app->stdout, qr/Foo/, "$what: no dists listed";
    like $app->stderr, qr/\b\Q$module\E\b/, "$what: the error names $module" or diag $app->stderr;
}

done_testing;
