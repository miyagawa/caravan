# caravan: a project requiring DB_File, a core module some perls build without, gets it from
# core or installs it. From cpm's xt/24_core.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Config;
use Module::Metadata;

sub has_DB_File {
    my @inc = @_;
    my @core = (
        (grep {$_} @Config{qw(vendorarch vendorlibexp)}),
        @Config{qw(archlibexp privlibexp)},
    );
    my $info = Module::Metadata->new_from_module('DB_File', inc => [@core, @inc]);
    $info ? 1 : 0;
}

note has_DB_File() ? "Already has DB_File" : "Does not have DB_File";

my $app = cli();
$app->write_cpanfile("requires 'DB_File';\n");
$app->run("install", "--local");
is $app->exit_code, 0 or diag $app->stderr;

my $local = $app->dir->child("local/lib/perl5");
ok has_DB_File("$local", "$local/$Config{archname}");
$app->run("exec", "--", "perl", "-MDB_File", "-e", 'print $INC{"DB_File.pm"}');
is $app->exit_code, 0 or diag $app->stderr;
ok $app->stdout, "DB_File loads in the project: " . $app->stdout;

done_testing;
