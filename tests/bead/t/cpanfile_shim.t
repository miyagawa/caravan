# bead: a cpanfile is evaluated as Module::CPANfile evaluates it: a last comment without a
# newline, or __END__, ends it; what it prints doesn't get in the way, and what it warns is
# shown; an error names the cpanfile and its line.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli();

my $reads = sub {
    my ($text, $name) = @_;
    $app->write_file("cf", $text);
    $app->cmd($bead, "debug", "cpanfile", "cf");
    is $app->exit_code, 0, "$name: read" or diag $app->stderr;
    like $app->stdout, qr/"requires":\{"Try::Tiny":"0"\}/, "$name: its requirements";
};

$reads->("requires 'Try::Tiny';\n# vim: ft=perl", "a last comment without a newline");
$reads->("requires 'Try::Tiny';\n__END__\nrequires 'Not::This';\n", "__END__");
$reads->("print qq{debug\\n};\nrequires 'Try::Tiny';\n", "a print");

$app->write_file("cf", "warn qq{a warning\\n};\nrequires 'Try::Tiny';\n");
$app->cmd($bead, "debug", "cpanfile", "cf");
is $app->exit_code, 0;
like $app->stderr, qr/^a warning$/m, "its warnings are shown";

$app->write_file("cf", "requires 'A';\n\nrequires 'Foo' 'bar';\n");
$app->cmd($bead, "debug", "cpanfile", "cf");
isnt $app->exit_code, 0, "a syntax error fails";
like $app->stderr, qr/syntax error at cf line 3\b/, "naming the file and line";
unlike $app->stderr, qr/\(eval \d+\)/;

# `require` for `requires`: said as a typo, not with perl's @INC
$app->write_cpanfile("requires 'Try::Tiny';\n  require 'Bead::Test::NoSuchModule';\n");
$app->cmd($bead, "install");
isnt $app->exit_code, 0, "a require that can't load fails";
is $app->stderr, "error: cpanfile line 2: `require 'Bead::Test::NoSuchModule'`: did you mean `requires`?\n", "naming the line, and requires" or diag $app->stderr;
$app->cmd($bead, "carmel", "install");
like $app->stderr, qr/Can't locate Bead::Test::NoSuchModule in \@INC/, "the carmel front end: perl's message";

done_testing;
