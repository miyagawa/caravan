# bead: native exec uses .bead/env.json and Bead::Isolate (site_perl off @INC), not
# Carmel's .carmel/MySetup.pm; bead carmel keeps Carmel's runtime.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->cmd($bead, "exec", "--", "perl", "-e1");
isnt $app->exit_code, 0;
like $app->stderr, qr/run `bead install` first/;

$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.bead/env.json')->exists, ".bead/env.json";
ok !$app->dir->child('.carmel')->exists, "no .carmel/";

$app->cmd($bead, "exec", "--", "perl", "-MTry::Tiny", "-e", 'print $INC{"Try/Tiny.pm"}, "\n"; print grep(/site_perl/, @INC) ? "site\n" : "isolated\n"; print $INC{"Bead/Isolate.pm"} ? "hook\n" : "nohook\n"');
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr{/blib/lib/Try/Tiny\.pm$}m, "loads from the artifact repository";
like $app->stdout, qr/^isolated$/m, "site_perl is off \@INC";
like $app->stdout, qr/^hook$/m;

$app->cmd($bead, "exec", "--", "perl", "-e", 'print eval { require Carmel::Setup; 1 } ? "carmel\n" : "no carmel\n"');
like $app->stdout, qr/^no carmel$/m, "Carmel's runtime isn't on \@INC under bead exec";

# bead run: scripts and perl switches get the project's perl; other commands run as with exec
my $probe = 'use Try::Tiny; print $INC{"Bead/Isolate.pm"} ? "isolated\n" : "not\n"';
$app->write_file("app.pl", "$probe;\n");
$app->dir->child("script")->mkpath;
$app->write_file("script/tool", "#!/usr/bin/perl\n$probe;\n");
$app->cmd($bead, "run", "app.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\n", "run app.pl";
$app->cmd($bead, "run", "script/tool");
is $app->stdout, "isolated\n", "run a script with a perl #!, whatever perl it names";
$app->cmd($bead, "run", "-MTry::Tiny", "-e", $probe);
is $app->stdout, "isolated\n", "run -e";
$app->cmd($bead, "run", "--", "sh", "-c", 'perl -e "' . "print qq{ok\\n}" . '"');
is $app->stdout, "ok\n", "run CMD is exec";

# bead carmel install: Carmel's runtime, as before
my $carmel = cli();
$carmel->write_cpanfile("requires 'Try::Tiny';\n");
$carmel->run_ok("install");
ok $carmel->dir->child('.carmel/MySetup.pm')->exists, "bead carmel writes .carmel/MySetup.pm";
$carmel->run_ok("exec", "perl", "-e", 'print $INC{"Carmel/Setup.pm"} ? "carmel\n" : "none\n"');
like $carmel->stdout, qr/^carmel$/m;

done_testing;
