# copper: native exec uses .copper/env.json and Copper::Isolate (site_perl off @INC), not
# Carmel's .carmel/MySetup.pm; copper carmel keeps Carmel's runtime.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();

my $copper = Copper::XT::copper_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->cmd($copper, "exec", "--", "perl", "-e1");
isnt $app->exit_code, 0;
like $app->stderr, qr/run `copper install` first/;

$app->cmd($copper, "install");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.copper/env.json')->exists, ".copper/env.json";
ok !$app->dir->child('.carmel')->exists, "no .carmel/";

$app->cmd($copper, "exec", "--", "perl", "-MTry::Tiny", "-e", 'print $INC{"Try/Tiny.pm"}, "\n"; print grep(/site_perl/, @INC) ? "site\n" : "isolated\n"; print $INC{"Copper/Isolate.pm"} ? "hook\n" : "nohook\n"');
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr{/blib/lib/Try/Tiny\.pm$}m, "loads from the store";
like $app->stdout, qr/^isolated$/m, "site_perl is off \@INC";
like $app->stdout, qr/^hook$/m;

$app->cmd($copper, "exec", "--", "perl", "-e", 'print eval { require Carmel::Setup; 1 } ? "carmel\n" : "no carmel\n"');
like $app->stdout, qr/^no carmel$/m, "Carmel's runtime isn't on \@INC under copper exec";

$app->cmd($copper, "run", "perl", "-e1");
isnt $app->exit_code, 0, "no native run: copper exec does it";

# copper carmel install: Carmel's runtime, as before
my $carmel = cli();
$carmel->write_cpanfile("requires 'Try::Tiny';\n");
$carmel->run_ok("install");
ok $carmel->dir->child('.carmel/MySetup.pm')->exists, "copper carmel writes .carmel/MySetup.pm";
$carmel->run_ok("exec", "perl", "-e", 'print $INC{"Carmel/Setup.pm"} ? "carmel\n" : "none\n"');
like $carmel->stdout, qr/^carmel$/m;

done_testing;
