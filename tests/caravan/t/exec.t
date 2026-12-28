# caravan: caravan exec uses .caravan/env.json and Caravan::Isolate (site_perl off @INC), not
# Carmel's .carmel/MySetup.pm.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->run("exec", "--", "perl", "-e1");
isnt $app->exit_code, 0;
like $app->stderr, qr/run `caravan install` first/;

$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.caravan/env.json')->exists, ".caravan/env.json";
ok !$app->dir->child('.carmel')->exists, "no .carmel/";

# from Carmel's t/devel.t: only the cpanfile's modules load, not the perl's site_perl (Moose,
# if this perl has it) nor another project's build in the same artifact repository
$app->run("exec", "--", "perl", "-e", "use Moose; warn \$INC{'Moose.pm'}");
isnt $app->exit_code, 0, "a module the cpanfile doesn't declare doesn't load";
like $app->stderr, qr/Can't locate Moose\.pm/;
my $other = cli();
$other->write_cpanfile("requires 'Class::Tiny';\n");
$other->run("install");
is $other->exit_code, 0 or diag $other->stderr;
$other->run("exec", "--", "perl", "-MClass::Tiny", "-e", 'print $INC{"Class/Tiny.pm"}');
like $other->stdout, qr{/Class-Tiny-[\d.]+/blib/lib/Class/Tiny\.pm$}, "another project's build of Class::Tiny";
$app->run("exec", "--", "perl", "-MClass::Tiny", "-e1");
isnt $app->exit_code, 0, "... doesn't load in this project";
like $app->stderr, qr/Can't locate Class\/Tiny\.pm/;

$app->run("exec", "--", "perl", "-MTry::Tiny", "-e", 'print $INC{"Try/Tiny.pm"}, "\n"; print grep(/site_perl/, @INC) ? "site\n" : "isolated\n"; print $INC{"Caravan/Isolate.pm"} ? "hook\n" : "nohook\n"');
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr{/blib/lib/Try/Tiny\.pm$}m, "loads from the artifact repository";
like $app->stdout, qr/^isolated$/m, "site_perl is off \@INC";
like $app->stdout, qr/^hook$/m;

$app->run("exec", "--", "perl", "-e", 'print eval { require Carmel::Setup; 1 } ? "carmel\n" : "no carmel\n"');
like $app->stdout, qr/^no carmel$/m, "Carmel's runtime isn't on \@INC under caravan exec";

# caravan run: scripts and perl switches get the project's perl; other commands run as with exec
my $probe = 'use Try::Tiny; print $INC{"Caravan/Isolate.pm"} ? "isolated\n" : "not\n"';
$app->write_file("app.pl", "$probe;\n");
$app->dir->child("script")->mkpath;
$app->write_file("script/tool", "#!/usr/bin/perl\n$probe;\n");
$app->run("run", "app.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\n", "run app.pl";
$app->run("run", "script/tool");
is $app->stdout, "isolated\n", "run a script with a perl #!, whatever perl it names";
$app->run("run", "-MTry::Tiny", "-e", $probe);
is $app->stdout, "isolated\n", "run -e";
$app->run("run", "--", "sh", "-c", 'perl -e "' . "print qq{ok\\n}" . '"');
is $app->stdout, "ok\n", "run CMD is exec";

done_testing;
